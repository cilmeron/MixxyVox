#include <ntddk.h>
#include <wdmsec.h>
#include <initguid.h>
#include "mixxyvox_vad.h"
#include <ntstrsafe.h>

// {8E4C7A10-3F21-4B89-9D4E-12A345B67801}
DEFINE_GUID(GUID_MIXXYVOX_TOPOLOGY_CATEGORY,
    0x8e4c7a10, 0x3f21, 0x4b89, 0x9d, 0x4e, 0x12, 0xa3, 0x45, 0xb6, 0x78, 0x01);

// {8E4C7A10-3F21-4B89-9D4E-12A345B67802}
DEFINE_GUID(GUID_MIXXYVOX_WAVE_NAME_0,
    0x8e4c7a10, 0x3f21, 0x4b89, 0x9d, 0x4e, 0x12, 0xa3, 0x45, 0xb6, 0x78, 0x02);
// {8E4C7A10-3F21-4B89-9D4E-12A345B67803}
DEFINE_GUID(GUID_MIXXYVOX_WAVE_NAME_1,
    0x8e4c7a10, 0x3f21, 0x4b89, 0x9d, 0x4e, 0x12, 0xa3, 0x45, 0xb6, 0x78, 0x03);
// {8E4C7A10-3F21-4B89-9D4E-12A345B67804}
DEFINE_GUID(GUID_MIXXYVOX_WAVE_NAME_2,
    0x8e4c7a10, 0x3f21, 0x4b89, 0x9d, 0x4e, 0x12, 0xa3, 0x45, 0xb6, 0x78, 0x04);
// {8E4C7A10-3F21-4B89-9D4E-12A345B67805}
DEFINE_GUID(GUID_MIXXYVOX_WAVE_NAME_3,
    0x8e4c7a10, 0x3f21, 0x4b89, 0x9d, 0x4e, 0x12, 0xa3, 0x45, 0xb6, 0x78, 0x05);

#define MIXXYVOX_POOL_TAG 'xmxV'

// ============================================================================
// Global Ring Buffers & Control Device State
// ============================================================================

typedef struct _MIXXYVOX_SLOT_RING {
    KSPIN_LOCK Lock;
    PUCHAR Buffer;
    ULONG WritePos;
    ULONG ReadPos;
    ULONG AvailableBytes;
    LONG Streaming;
} MIXXYVOX_SLOT_RING, *PMIXXYVOX_SLOT_RING;

static MIXXYVOX_SLOT_RING g_Slots[MIXXYVOX_MAX_INSTANCES];
static LONG g_NextSlotIndex = 0;
static PDEVICE_OBJECT g_ControlDevice = NULL;
static PDRIVER_DISPATCH g_PcCreate = NULL;
static PDRIVER_DISPATCH g_PcClose = NULL;
static PDRIVER_DISPATCH g_PcDeviceControl = NULL;
static PDRIVER_UNLOAD g_PcUnload = NULL;

static VOID InitGlobalSlots(VOID)
{
    for (ULONG i = 0; i < MIXXYVOX_MAX_INSTANCES; ++i) {
        KeInitializeSpinLock(&g_Slots[i].Lock);
        g_Slots[i].Buffer = NULL; // Allocated lazily when PnP instance starts
        g_Slots[i].WritePos = 0;
        g_Slots[i].ReadPos = 0;
        g_Slots[i].AvailableBytes = 0;
        g_Slots[i].Streaming = 0;
    }
    g_NextSlotIndex = 0;
}

static VOID FreeGlobalSlots(VOID)
{
    for (ULONG i = 0; i < MIXXYVOX_MAX_INSTANCES; ++i) {
        if (g_Slots[i].Buffer) {
            ExFreePoolWithTag(g_Slots[i].Buffer, MIXXYVOX_POOL_TAG);
            g_Slots[i].Buffer = NULL;
        }
    }
}

static NTSTATUS EnsureSlotBuffer(ULONG slot)
{
    if (slot >= MIXXYVOX_MAX_INSTANCES) {
        return STATUS_INVALID_PARAMETER;
    }
    if (!g_Slots[slot].Buffer) {
        PUCHAR mem = (PUCHAR)ExAllocatePoolWithTag(NonPagedPoolNx, MIXXYVOX_RING_BYTES, MIXXYVOX_POOL_TAG);
        if (!mem) {
            return STATUS_INSUFFICIENT_RESOURCES;
        }
        RtlZeroMemory(mem, MIXXYVOX_RING_BYTES);
        KLOCK_QUEUE_HANDLE lqh;
        KeAcquireInStackQueuedSpinLock(&g_Slots[slot].Lock, &lqh);
        if (!g_Slots[slot].Buffer) {
            g_Slots[slot].Buffer = mem;
            mem = NULL;
        }
        KeReleaseInStackQueuedSpinLock(&lqh);
        if (mem) {
            ExFreePoolWithTag(mem, MIXXYVOX_POOL_TAG);
        }
    }
    return STATUS_SUCCESS;
}

static VOID SlotWriteBytes(ULONG slot, const UCHAR* data, ULONG byteCount)
{
    if (slot >= MIXXYVOX_MAX_INSTANCES || !g_Slots[slot].Buffer || byteCount == 0) {
        return;
    }
    PMIXXYVOX_SLOT_RING r = &g_Slots[slot];
    KLOCK_QUEUE_HANDLE lqh;
    KeAcquireInStackQueuedSpinLock(&r->Lock, &lqh);

    if (byteCount >= MIXXYVOX_RING_BYTES) {
        const UCHAR* tail = data + (byteCount - MIXXYVOX_RING_BYTES);
        RtlCopyMemory(r->Buffer, tail, MIXXYVOX_RING_BYTES);
        r->ReadPos = 0;
        r->WritePos = 0;
        r->AvailableBytes = MIXXYVOX_RING_BYTES;
        KeReleaseInStackQueuedSpinLock(&lqh);
        return;
    }

    // If overflowing, advance ReadPos to keep newest audio
    if (r->AvailableBytes + byteCount > MIXXYVOX_RING_BYTES) {
        ULONG drop = (r->AvailableBytes + byteCount) - MIXXYVOX_RING_BYTES;
        r->ReadPos = (r->ReadPos + drop) % MIXXYVOX_RING_BYTES;
        r->AvailableBytes -= drop;
    }

    ULONG first = min(byteCount, MIXXYVOX_RING_BYTES - r->WritePos);
    RtlCopyMemory(r->Buffer + r->WritePos, data, first);
    if (byteCount > first) {
        RtlCopyMemory(r->Buffer, data + first, byteCount - first);
    }
    r->WritePos = (r->WritePos + byteCount) % MIXXYVOX_RING_BYTES;
    r->AvailableBytes += byteCount;

    KeReleaseInStackQueuedSpinLock(&lqh);
}

static VOID SlotReadBytes(ULONG slot, UCHAR* dst, ULONG byteCount)
{
    if (slot >= MIXXYVOX_MAX_INSTANCES || !g_Slots[slot].Buffer || byteCount == 0) {
        if (dst && byteCount > 0) {
            RtlZeroMemory(dst, byteCount);
        }
        return;
    }
    PMIXXYVOX_SLOT_RING r = &g_Slots[slot];
    KLOCK_QUEUE_HANDLE lqh;
    KeAcquireInStackQueuedSpinLock(&r->Lock, &lqh);

    ULONG avail = r->AvailableBytes;
    ULONG toCopy = min(byteCount, avail);
    if (toCopy > 0) {
        ULONG first = min(toCopy, MIXXYVOX_RING_BYTES - r->ReadPos);
        RtlCopyMemory(dst, r->Buffer + r->ReadPos, first);
        if (toCopy > first) {
            RtlCopyMemory(dst + first, r->Buffer, toCopy - first);
        }
        r->ReadPos = (r->ReadPos + toCopy) % MIXXYVOX_RING_BYTES;
        r->AvailableBytes -= toCopy;
    }
    if (toCopy < byteCount) {
        RtlZeroMemory(dst + toCopy, byteCount - toCopy);
    }

    KeReleaseInStackQueuedSpinLock(&lqh);
}

static VOID SlotClear(ULONG slot)
{
    if (slot >= MIXXYVOX_MAX_INSTANCES || !g_Slots[slot].Buffer) {
        return;
    }
    PMIXXYVOX_SLOT_RING r = &g_Slots[slot];
    KLOCK_QUEUE_HANDLE lqh;
    KeAcquireInStackQueuedSpinLock(&r->Lock, &lqh);
    r->ReadPos = 0;
    r->WritePos = 0;
    r->AvailableBytes = 0;
    RtlZeroMemory(r->Buffer, MIXXYVOX_RING_BYTES);
    KeReleaseInStackQueuedSpinLock(&lqh);
}

// ============================================================================
// Control Device IRP Handlers (\\.\MixxyVoxVad)
// ============================================================================

static NTSTATUS ControlCreateClose(PDEVICE_OBJECT DeviceObject, PIRP Irp)
{
    if (DeviceObject == g_ControlDevice) {
        Irp->IoStatus.Status = STATUS_SUCCESS;
        Irp->IoStatus.Information = 0;
        IoCompleteRequest(Irp, IO_NO_INCREMENT);
        return STATUS_SUCCESS;
    }
    PIO_STACK_LOCATION irpSp = IoGetCurrentIrpStackLocation(Irp);
    if (irpSp->MajorFunction == IRP_MJ_CREATE && g_PcCreate) {
        return g_PcCreate(DeviceObject, Irp);
    }
    if (irpSp->MajorFunction == IRP_MJ_CLOSE && g_PcClose) {
        return g_PcClose(DeviceObject, Irp);
    }
    Irp->IoStatus.Status = STATUS_INVALID_DEVICE_REQUEST;
    Irp->IoStatus.Information = 0;
    IoCompleteRequest(Irp, IO_NO_INCREMENT);
    return STATUS_INVALID_DEVICE_REQUEST;
}

static NTSTATUS ControlDeviceControl(PDEVICE_OBJECT DeviceObject, PIRP Irp)
{
    if (DeviceObject != g_ControlDevice) {
        if (g_PcDeviceControl) {
            return g_PcDeviceControl(DeviceObject, Irp);
        }
        Irp->IoStatus.Status = STATUS_INVALID_DEVICE_REQUEST;
        Irp->IoStatus.Information = 0;
        IoCompleteRequest(Irp, IO_NO_INCREMENT);
        return STATUS_INVALID_DEVICE_REQUEST;
    }

    PIO_STACK_LOCATION irpSp = IoGetCurrentIrpStackLocation(Irp);
    ULONG code = irpSp->Parameters.DeviceIoControl.IoControlCode;
    ULONG inLen = irpSp->Parameters.DeviceIoControl.InputBufferLength;
    ULONG outLen = irpSp->Parameters.DeviceIoControl.OutputBufferLength;
    PVOID buf = Irp->AssociatedIrp.SystemBuffer;
    NTSTATUS status = STATUS_INVALID_DEVICE_REQUEST;
    ULONG_PTR info = 0;

    switch (code) {
    case IOCTL_MIXXYVOX_WRITE_AUDIO:
        if (inLen >= sizeof(MIXXYVOX_WRITE_HEADER) && buf) {
            PMIXXYVOX_WRITE_HEADER hdr = (PMIXXYVOX_WRITE_HEADER)buf;
            ULONG expectedBytes = hdr->FrameCount * MIXXYVOX_BLOCK_ALIGN;
            if (hdr->SlotIndex < MIXXYVOX_MAX_INSTANCES &&
                hdr->FrameCount <= MIXXYVOX_RING_FRAMES &&
                inLen >= sizeof(MIXXYVOX_WRITE_HEADER) + expectedBytes) {
                const UCHAR* pcm = (const UCHAR*)(hdr + 1);
                SlotWriteBytes(hdr->SlotIndex, pcm, expectedBytes);
                status = STATUS_SUCCESS;
            } else {
                status = STATUS_INVALID_PARAMETER;
            }
        } else {
            status = STATUS_BUFFER_TOO_SMALL;
        }
        break;

    case IOCTL_MIXXYVOX_CLEAR_SLOT:
        if (inLen >= sizeof(MIXXYVOX_CLEAR_REQ) && buf) {
            PMIXXYVOX_CLEAR_REQ req = (PMIXXYVOX_CLEAR_REQ)buf;
            if (req->SlotIndex < MIXXYVOX_MAX_INSTANCES) {
                SlotClear(req->SlotIndex);
                status = STATUS_SUCCESS;
            } else {
                status = STATUS_INVALID_PARAMETER;
            }
        } else {
            status = STATUS_BUFFER_TOO_SMALL;
        }
        break;

    case IOCTL_MIXXYVOX_GET_STATUS:
        if (outLen >= sizeof(MIXXYVOX_STATUS_RESP) && buf) {
            PMIXXYVOX_STATUS_RESP resp = (PMIXXYVOX_STATUS_RESP)buf;
            RtlZeroMemory(resp, sizeof(MIXXYVOX_STATUS_RESP));
            resp->Version = 0x00020000;
            resp->MaxSlots = MIXXYVOX_MAX_INSTANCES;
            resp->ActiveInstanceCount = (ULONG)g_NextSlotIndex;
            for (ULONG i = 0; i < MIXXYVOX_MAX_INSTANCES; ++i) {
                if (g_Slots[i].Streaming) {
                    if (i < 32) {
                        resp->StreamingMaskLow |= (1u << i);
                    } else {
                        resp->StreamingMaskHigh |= (1u << (i - 32));
                    }
                }
            }
            info = sizeof(MIXXYVOX_STATUS_RESP);
            status = STATUS_SUCCESS;
        } else {
            status = STATUS_BUFFER_TOO_SMALL;
        }
        break;

    default:
        break;
    }

    Irp->IoStatus.Status = status;
    Irp->IoStatus.Information = info;
    IoCompleteRequest(Irp, IO_NO_INCREMENT);
    return status;
}

// ============================================================================
// WaveRT Miniport & Stream (Capture / Microphone)
// ============================================================================

static KSDATARANGE_AUDIO g_WaveDataRange[] = {
    {
        {
            sizeof(KSDATARANGE_AUDIO),
            0,
            0,
            0,
            STATICGUIDOF(KSDATAFORMAT_TYPE_AUDIO),
            STATICGUIDOF(KSDATAFORMAT_SUBTYPE_PCM),
            STATICGUIDOF(KSDATAFORMAT_SPECIFIER_WAVEFORMATEX)
        },
        MIXXYVOX_CHANNELS,        // MaximumChannels
        MIXXYVOX_BITS_PER_SAMPLE, // MinimumBitsPerSample
        MIXXYVOX_BITS_PER_SAMPLE, // MaximumBitsPerSample
        MIXXYVOX_SAMPLE_RATE,     // MinimumSampleFrequency
        MIXXYVOX_SAMPLE_RATE      // MaximumSampleFrequency
    }
};

static PKSDATARANGE g_WavePinDataRanges[] = {
    (PKSDATARANGE)&g_WaveDataRange[0]
};

static KSDATARANGE g_WaveBridgeDataRange = {
    sizeof(KSDATARANGE), 0, 0, 0,
    STATICGUIDOF(KSDATAFORMAT_TYPE_AUDIO),
    STATICGUIDOF(KSDATAFORMAT_SUBTYPE_ANALOG),
    STATICGUIDOF(KSDATAFORMAT_SPECIFIER_NONE)
};

static PKSDATARANGE g_WaveBridgePinDataRanges[] = {
    &g_WaveBridgeDataRange
};

static PCPIN_DESCRIPTOR g_WavePins[] = {
    // Pin 0: Capture Stream Pin (Host)
    {
        1, 1, 0,
        NULL,
        {
            0, NULL, 0, NULL,
            SIZEOF_ARRAY(g_WavePinDataRanges),
            g_WavePinDataRanges,
            KSPIN_DATAFLOW_OUT,
            KSPIN_COMMUNICATION_SINK,
            &KSCATEGORY_AUDIO,
            NULL,
            0
        }
    },
    // Pin 1: Bridge Pin (from Topology)
    {
        0, 0, 0,
        NULL,
        {
            0, NULL, 0, NULL,
            SIZEOF_ARRAY(g_WaveBridgePinDataRanges),
            g_WaveBridgePinDataRanges,
            KSPIN_DATAFLOW_IN,
            KSPIN_COMMUNICATION_NONE,
            &KSCATEGORY_AUDIO,
            NULL,
            0
        }
    }
};

static PCCONNECTION_DESCRIPTOR g_WaveConnections[] = {
    { PCFILTER_NODE, 1, PCFILTER_NODE, 0 }
};

static PCFILTER_DESCRIPTOR g_WaveFilterDescriptor = {
    0,
    NULL,
    sizeof(PCPIN_DESCRIPTOR),
    SIZEOF_ARRAY(g_WavePins),
    g_WavePins,
    sizeof(PCNODE_DESCRIPTOR),
    0,
    NULL,
    SIZEOF_ARRAY(g_WaveConnections),
    g_WaveConnections,
    0,
    NULL
};

class CMiniportWaveRT;

class CMiniportWaveRTStream : public IMiniportWaveRTStreamNotification, public CUnknown
{
public:
    DECLARE_STD_UNKNOWN();
    IMP_IMiniportWaveRTStream;
    IMP_IMiniportWaveRTStreamNotification;

    CMiniportWaveRTStream(PUNKNOWN pUnknownOuter)
        : CUnknown(pUnknownOuter),
          m_SlotIndex(0),
          m_State(KSSTATE_STOP),
          m_pDmaBuffer(NULL),
          m_pDmaMdl(NULL),
          m_DmaBufferSize(0),
          m_WritePos(0),
          m_NotificationCount(0),
          m_NotificationEvent(NULL),
          m_LastBytesFromTick(0),
          m_StreamChannels(MIXXYVOX_CHANNELS)
    {
        m_LastQpc.QuadPart = 0;
        m_QpcFreq.QuadPart = 1;
        KeInitializeTimer(&m_Timer);
        KeInitializeDpc(&m_Dpc, TimerDpcStatic, this);
    }

    ~CMiniportWaveRTStream()
    {
        KeCancelTimer(&m_Timer);
        KeFlushQueuedDpcs();
        if (m_SlotIndex < MIXXYVOX_MAX_INSTANCES) {
            InterlockedExchange(&g_Slots[m_SlotIndex].Streaming, 0);
        }
        if (m_pDmaMdl) {
            MmUnmapLockedPages(m_pDmaBuffer, m_pDmaMdl);
            MmFreePagesFromMdl(m_pDmaMdl);
            ExFreePool(m_pDmaMdl);
            m_pDmaMdl = NULL;
            m_pDmaBuffer = NULL;
        }
    }

    NTSTATUS Init(ULONG slotIndex)
    {
        m_SlotIndex = slotIndex;
        KeQueryPerformanceCounter(&m_QpcFreq);
        return STATUS_SUCCESS;
    }

    static VOID TimerDpcStatic(PKDPC, PVOID DeferredContext, PVOID, PVOID)
    {
        ((CMiniportWaveRTStream*)DeferredContext)->OnTimerDpc();
    }

    VOID OnTimerDpc()
    {
        if (m_State != KSSTATE_RUN || !m_pDmaBuffer || m_DmaBufferSize == 0) {
            return;
        }

        LARGE_INTEGER now = KeQueryPerformanceCounter(NULL);
        LONGLONG deltaQpc = now.QuadPart - m_LastQpc.QuadPart;
        if (deltaQpc <= 0) {
            return;
        }

        ULONG frames = (ULONG)((deltaQpc * MIXXYVOX_SAMPLE_RATE) / m_QpcFreq.QuadPart);
        if (frames == 0) {
            return;
        }
        // Advance m_LastQpc by exact consumed frames to avoid long-term clock drift
        LONGLONG consumedQpc = ((LONGLONG)frames * m_QpcFreq.QuadPart) / MIXXYVOX_SAMPLE_RATE;
        m_LastQpc.QuadPart += consumedQpc;

        ULONG streamBlockAlign = m_StreamChannels * (MIXXYVOX_BITS_PER_SAMPLE / 8);
        ULONG bytesToWrite = frames * streamBlockAlign;
        if (bytesToWrite > m_DmaBufferSize) {
            bytesToWrite = m_DmaBufferSize;
        }
        ULONG framesToCopy = bytesToWrite / streamBlockAlign;
        bytesToWrite = framesToCopy * streamBlockAlign;

        ULONG oldPos = m_WritePos;
        if (m_StreamChannels == 1) {
            // Read 2ch stereo frames from ring and downmix to 1ch mono in DMA buffer
            static const ULONG CHUNK = 256;
            SHORT stereoTmp[CHUNK * 2];
            ULONG rem = framesToCopy;
            ULONG dstOff = m_WritePos;
            while (rem > 0) {
                ULONG n = min(rem, CHUNK);
                SlotReadBytes(m_SlotIndex, (PUCHAR)stereoTmp, n * MIXXYVOX_BLOCK_ALIGN);
                for (ULONG i = 0; i < n; ++i) {
                    LONG avg = ((LONG)stereoTmp[i * 2] + (LONG)stereoTmp[i * 2 + 1]) / 2;
                    SHORT mono = (SHORT)avg;
                    RtlCopyMemory(m_pDmaBuffer + dstOff, &mono, sizeof(SHORT));
                    dstOff = (dstOff + sizeof(SHORT)) % m_DmaBufferSize;
                }
                rem -= n;
            }
        } else {
            ULONG first = min(bytesToWrite, m_DmaBufferSize - m_WritePos);
            SlotReadBytes(m_SlotIndex, m_pDmaBuffer + m_WritePos, first);
            if (bytesToWrite > first) {
                SlotReadBytes(m_SlotIndex, m_pDmaBuffer, bytesToWrite - first);
            }
        }
        m_WritePos = (m_WritePos + bytesToWrite) % m_DmaBufferSize;

        if (m_NotificationEvent && m_NotificationCount > 0) {
            ULONG periodBytes = m_DmaBufferSize / m_NotificationCount;
            if (periodBytes > 0) {
                ULONG prevBucket = oldPos / periodBytes;
                ULONG nextBucket = m_WritePos / periodBytes;
                if (prevBucket != nextBucket || m_WritePos < oldPos) {
                    KeSetEvent(m_NotificationEvent, 0, FALSE);
                }
            }
        }
    }

private:
    ULONG m_SlotIndex;
    KSSTATE m_State;
    PUCHAR m_pDmaBuffer;
    PMDL m_pDmaMdl;
    ULONG m_DmaBufferSize;
    volatile ULONG m_WritePos;
    ULONG m_NotificationCount;
    PKEVENT m_NotificationEvent;
    LARGE_INTEGER m_LastQpc;
    LARGE_INTEGER m_QpcFreq;
    ULONG m_LastBytesFromTick;
    ULONG m_StreamChannels;
    KTIMER m_Timer;
    KDPC m_Dpc;
};

STDMETHODIMP CMiniportWaveRTStream::NonDelegatingQueryInterface(REFIID Interface, PVOID* Object)
{
    if (IsEqualGUIDAligned(Interface, IID_IUnknown) ||
        IsEqualGUIDAligned(Interface, IID_IMiniportWaveRTStream) ||
        IsEqualGUIDAligned(Interface, IID_IMiniportWaveRTStreamNotification)) {
        *Object = PVOID(PMINIPORTWAVERTSTREAMNOTIFICATION(this));
        PUNKNOWN(*Object)->AddRef();
        return STATUS_SUCCESS;
    }
    *Object = NULL;
    return STATUS_INVALID_PARAMETER;
}

STDMETHODIMP CMiniportWaveRTStream::AllocateAudioBuffer(ULONG RequestedSize, PMDL* AudioBufferMdl, ULONG* ActualSize, ULONG* OffsetFromFirstPage, MEMORY_CACHING_TYPE* CacheType)
{
    return AllocateBufferWithNotification(0, RequestedSize, AudioBufferMdl, ActualSize, OffsetFromFirstPage, CacheType);
}

STDMETHODIMP_(VOID) CMiniportWaveRTStream::FreeAudioBuffer(PMDL AudioBufferMdl, ULONG BufferSize)
{
    UNREFERENCED_PARAMETER(AudioBufferMdl);
    UNREFERENCED_PARAMETER(BufferSize);
}

STDMETHODIMP CMiniportWaveRTStream::AllocateBufferWithNotification(ULONG NotificationCount, ULONG RequestedSize, PMDL* AudioBufferMdl, ULONG* ActualSize, ULONG* OffsetFromFirstPage, MEMORY_CACHING_TYPE* CacheType)
{
    if (RequestedSize == 0) {
        return STATUS_INVALID_PARAMETER;
    }

    ULONG alignedSize = (RequestedSize + MIXXYVOX_BLOCK_ALIGN - 1) & ~(MIXXYVOX_BLOCK_ALIGN - 1);
    PHYSICAL_ADDRESS low = { 0 };
    PHYSICAL_ADDRESS high = { (ULONG)-1, -1 };
    PHYSICAL_ADDRESS skip = { 0 };

    PMDL mdl = MmAllocatePagesForMdlEx(low, high, skip, alignedSize, MmCached, MM_ALLOCATE_FULLY_REQUIRED);
    if (!mdl) {
        return STATUS_INSUFFICIENT_RESOURCES;
    }

    PUCHAR mapped = (PUCHAR)MmMapLockedPagesSpecifyCache(mdl, KernelMode, MmCached, NULL, FALSE, NormalPagePriority);
    if (!mapped) {
        MmFreePagesFromMdl(mdl);
        ExFreePool(mdl);
        return STATUS_INSUFFICIENT_RESOURCES;
    }
    RtlZeroMemory(mapped, alignedSize);

    m_pDmaMdl = mdl;
    m_pDmaBuffer = mapped;
    m_DmaBufferSize = alignedSize;
    m_NotificationCount = NotificationCount;
    m_WritePos = 0;

    *AudioBufferMdl = mdl;
    *ActualSize = alignedSize;
    *OffsetFromFirstPage = 0;
    *CacheType = MmCached;
    return STATUS_SUCCESS;
}

STDMETHODIMP_(VOID) CMiniportWaveRTStream::FreeBufferWithNotification(PMDL AudioBufferMdl, ULONG BufferSize)
{
    UNREFERENCED_PARAMETER(AudioBufferMdl);
    UNREFERENCED_PARAMETER(BufferSize);
}

STDMETHODIMP CMiniportWaveRTStream::RegisterNotificationEvent(PKEVENT NotificationEvent)
{
    m_NotificationEvent = NotificationEvent;
    return STATUS_SUCCESS;
}

STDMETHODIMP CMiniportWaveRTStream::UnregisterNotificationEvent(PKEVENT NotificationEvent)
{
    if (m_NotificationEvent == NotificationEvent) {
        m_NotificationEvent = NULL;
    }
    return STATUS_SUCCESS;
}

STDMETHODIMP_(VOID) CMiniportWaveRTStream::GetHWLatency(PKSRTAUDIO_HWLATENCY hwLatency)
{
    hwLatency->FifoSize = MIXXYVOX_BLOCK_ALIGN * 48; // 1ms
    hwLatency->ChipsetDelay = 0;
    hwLatency->CodecDelay = 0;
}

STDMETHODIMP CMiniportWaveRTStream::GetPositionRegister(PKSRTAUDIO_HWREGISTER Register)
{
    UNREFERENCED_PARAMETER(Register);
    return STATUS_NOT_SUPPORTED;
}

STDMETHODIMP CMiniportWaveRTStream::GetClockRegister(PKSRTAUDIO_HWREGISTER Register)
{
    UNREFERENCED_PARAMETER(Register);
    return STATUS_NOT_SUPPORTED;
}

STDMETHODIMP CMiniportWaveRTStream::GetPosition(PKSAUDIO_POSITION Position)
{
    if (!Position) {
        return STATUS_INVALID_PARAMETER;
    }
    Position->PlayOffset = m_WritePos;
    Position->WriteOffset = m_WritePos;
    return STATUS_SUCCESS;
}

STDMETHODIMP CMiniportWaveRTStream::SetFormat(PKSDATAFORMAT DataFormat)
{
    if (DataFormat && DataFormat->FormatSize >= sizeof(KSDATAFORMAT_WAVEFORMATEX)) {
        PKSDATAFORMAT_WAVEFORMATEX wf = (PKSDATAFORMAT_WAVEFORMATEX)DataFormat;
        if (wf->WaveFormatEx.nChannels == 1 || wf->WaveFormatEx.nChannels == 2) {
            m_StreamChannels = wf->WaveFormatEx.nChannels;
        }
    }
    return STATUS_SUCCESS;
}

STDMETHODIMP CMiniportWaveRTStream::SetState(KSSTATE State)
{
    if (State == KSSTATE_RUN && m_State != KSSTATE_RUN) {
        m_State = KSSTATE_RUN;
        m_LastQpc = KeQueryPerformanceCounter(NULL);
        if (m_SlotIndex < MIXXYVOX_MAX_INSTANCES) {
            InterlockedExchange(&g_Slots[m_SlotIndex].Streaming, 1);
        }
        ExSetTimerResolution(10000, TRUE); // 1ms kernel timer resolution while streaming
        LARGE_INTEGER due;
        due.QuadPart = -20000; // 2ms
        KeSetTimerEx(&m_Timer, due, 2, &m_Dpc);
    } else if (State != KSSTATE_RUN) {
        if (m_State == KSSTATE_RUN) {
            ExSetTimerResolution(0, FALSE);
        }
        m_State = State;
        KeCancelTimer(&m_Timer);
        if (m_SlotIndex < MIXXYVOX_MAX_INSTANCES) {
            InterlockedExchange(&g_Slots[m_SlotIndex].Streaming, 0);
        }
        if (State == KSSTATE_STOP) {
            m_WritePos = 0;
        }
    }
    return STATUS_SUCCESS;
}

class CMiniportWaveRT : public IMiniportWaveRT, public CUnknown
{
public:
    DECLARE_STD_UNKNOWN();
    IMP_IMiniportWaveRT;

    CMiniportWaveRT(PUNKNOWN pUnknownOuter, ULONG slotIndex)
        : CUnknown(pUnknownOuter), m_SlotIndex(slotIndex)
    {}

    ~CMiniportWaveRT() {}

private:
    ULONG m_SlotIndex;
};

STDMETHODIMP CMiniportWaveRT::NonDelegatingQueryInterface(REFIID Interface, PVOID* Object)
{
    if (IsEqualGUIDAligned(Interface, IID_IUnknown) ||
        IsEqualGUIDAligned(Interface, IID_IMiniport) ||
        IsEqualGUIDAligned(Interface, IID_IMiniportWaveRT)) {
        *Object = PVOID(PMINIPORTWAVERT(this));
        PUNKNOWN(*Object)->AddRef();
        return STATUS_SUCCESS;
    }
    *Object = NULL;
    return STATUS_INVALID_PARAMETER;
}

STDMETHODIMP CMiniportWaveRT::GetDescription(PPCFILTER_DESCRIPTOR* Description)
{
    *Description = &g_WaveFilterDescriptor;
    return STATUS_SUCCESS;
}

STDMETHODIMP CMiniportWaveRT::DataRangeIntersection(ULONG, PKSDATARANGE, PKSDATARANGE, ULONG, PVOID, PULONG)
{
    return STATUS_NOT_IMPLEMENTED;
}

STDMETHODIMP CMiniportWaveRT::Init(PUNKNOWN UnknownAdapter, PRESOURCELIST ResourceList, PPORTWAVERT Port)
{
    UNREFERENCED_PARAMETER(UnknownAdapter);
    UNREFERENCED_PARAMETER(ResourceList);
    UNREFERENCED_PARAMETER(Port);
    return STATUS_SUCCESS;
}

STDMETHODIMP CMiniportWaveRT::GetDeviceDescription(PDEVICE_DESCRIPTION DeviceDescription)
{
    RtlZeroMemory(DeviceDescription, sizeof(DEVICE_DESCRIPTION));
    DeviceDescription->Version = DEVICE_DESCRIPTION_VERSION;
    DeviceDescription->Master = TRUE;
    DeviceDescription->ScatterGather = TRUE;
    DeviceDescription->Dma32BitAddresses = TRUE;
    DeviceDescription->InterfaceType = PCIBus;
    DeviceDescription->MaximumLength = 0xFFFFFFFF;
    return STATUS_SUCCESS;
}

STDMETHODIMP CMiniportWaveRT::NewStream(PMINIPORTWAVERTSTREAM* Stream, PPORTWAVERTSTREAM PortStream, ULONG Pin, BOOLEAN Capture, PKSDATAFORMAT DataFormat)
{
    UNREFERENCED_PARAMETER(PortStream);
    UNREFERENCED_PARAMETER(Pin);
    UNREFERENCED_PARAMETER(DataFormat);
    if (!Capture) {
        return STATUS_INVALID_PARAMETER;
    }
    CMiniportWaveRTStream* s = new (NonPagedPoolNx, MIXXYVOX_POOL_TAG) CMiniportWaveRTStream(NULL);
    if (!s) {
        return STATUS_INSUFFICIENT_RESOURCES;
    }
    s->AddRef();
    NTSTATUS status = s->Init(m_SlotIndex);
    if (!NT_SUCCESS(status)) {
        s->Release();
        return status;
    }
    *Stream = PMINIPORTWAVERTSTREAM(s);
    return STATUS_SUCCESS;
}

// ============================================================================
// Topology Miniport (Microphone Jack -> Wave Bridge)
// ============================================================================

static KSDATARANGE g_TopoBridgeRange = {
    sizeof(KSDATARANGE), 0, 0, 0,
    STATICGUIDOF(KSDATAFORMAT_TYPE_AUDIO),
    STATICGUIDOF(KSDATAFORMAT_SUBTYPE_ANALOG),
    STATICGUIDOF(KSDATAFORMAT_SPECIFIER_NONE)
};

static PKSDATARANGE g_TopoRanges[] = { &g_TopoBridgeRange };

static PCPIN_DESCRIPTOR g_TopoPins[] = {
    // Pin 0: Microphone Physical Input
    {
        0, 0, 0, NULL,
        {
            0, NULL, 0, NULL,
            SIZEOF_ARRAY(g_TopoRanges), g_TopoRanges,
            KSPIN_DATAFLOW_IN,
            KSPIN_COMMUNICATION_NONE,
            &KSNODETYPE_MICROPHONE,
            NULL,
            0
        }
    },
    // Pin 1: Bridge Out to WaveRT
    {
        0, 0, 0, NULL,
        {
            0, NULL, 0, NULL,
            SIZEOF_ARRAY(g_TopoRanges), g_TopoRanges,
            KSPIN_DATAFLOW_OUT,
            KSPIN_COMMUNICATION_NONE,
            &KSCATEGORY_AUDIO,
            NULL,
            0
        }
    }
};

static PCCONNECTION_DESCRIPTOR g_TopoConnections[] = {
    { PCFILTER_NODE, 0, PCFILTER_NODE, 1 }
};

static PCFILTER_DESCRIPTOR g_TopoFilterDescriptor = {
    0, NULL,
    sizeof(PCPIN_DESCRIPTOR), SIZEOF_ARRAY(g_TopoPins), g_TopoPins,
    sizeof(PCNODE_DESCRIPTOR), 0, NULL,
    SIZEOF_ARRAY(g_TopoConnections), g_TopoConnections,
    0, NULL
};

class CMiniportTopology : public IMiniportTopology, public CUnknown
{
public:
    DECLARE_STD_UNKNOWN();
    IMP_IMiniportTopology;

    CMiniportTopology(PUNKNOWN pUnknownOuter) : CUnknown(pUnknownOuter) {}
    ~CMiniportTopology() {}
};

STDMETHODIMP CMiniportTopology::NonDelegatingQueryInterface(REFIID Interface, PVOID* Object)
{
    if (IsEqualGUIDAligned(Interface, IID_IUnknown) ||
        IsEqualGUIDAligned(Interface, IID_IMiniport) ||
        IsEqualGUIDAligned(Interface, IID_IMiniportTopology)) {
        *Object = PVOID(PMINIPORTTOPOLOGY(this));
        PUNKNOWN(*Object)->AddRef();
        return STATUS_SUCCESS;
    }
    *Object = NULL;
    return STATUS_INVALID_PARAMETER;
}

STDMETHODIMP CMiniportTopology::GetDescription(PPCFILTER_DESCRIPTOR* Description)
{
    *Description = &g_TopoFilterDescriptor;
    return STATUS_SUCCESS;
}

STDMETHODIMP CMiniportTopology::DataRangeIntersection(ULONG, PKSDATARANGE, PKSDATARANGE, ULONG, PVOID, PULONG)
{
    return STATUS_NOT_IMPLEMENTED;
}

STDMETHODIMP CMiniportTopology::Init(PUNKNOWN, PRESOURCELIST, PPORTTOPOLOGY)
{
    return STATUS_SUCCESS;
}

// ============================================================================
// Adapter StartDevice / AddDevice / DriverEntry
// ============================================================================

static NTSTATUS InstallSubdevicePair(PDEVICE_OBJECT DeviceObject, PIRP Irp, PRESOURCELIST ResourceList, ULONG slotIndex, LPCWSTR waveName, LPCWSTR topoName, ULONG* outStep)
{
    PPORT wavePort = NULL;
    PPORT topoPort = NULL;

    *outStep = 1;
    NTSTATUS status = PcNewPort(&wavePort, CLSID_PortWaveRT);
    if (!NT_SUCCESS(status)) return status;

    *outStep = 2;
    status = PcNewPort(&topoPort, CLSID_PortTopology);
    if (!NT_SUCCESS(status)) {
        wavePort->Release();
        return status;
    }

    *outStep = 3;
    CMiniportWaveRT* waveMini = new (NonPagedPoolNx, MIXXYVOX_POOL_TAG) CMiniportWaveRT(NULL, slotIndex);
    CMiniportTopology* topoMini = new (NonPagedPoolNx, MIXXYVOX_POOL_TAG) CMiniportTopology(NULL);
    if (!waveMini || !topoMini) {
        if (waveMini) delete waveMini;
        if (topoMini) delete topoMini;
        wavePort->Release();
        topoPort->Release();
        return STATUS_INSUFFICIENT_RESOURCES;
    }
    waveMini->AddRef();
    topoMini->AddRef();

    *outStep = 4;
    status = wavePort->Init(DeviceObject, Irp, PMINIPORT(waveMini), NULL, ResourceList);
    if (NT_SUCCESS(status)) {
        *outStep = 5;
        status = topoPort->Init(DeviceObject, Irp, PMINIPORT(topoMini), NULL, ResourceList);
    }
    if (NT_SUCCESS(status)) {
        *outStep = 6;
        status = PcRegisterSubdevice(DeviceObject, (PWSTR)waveName, wavePort);
    }
    if (NT_SUCCESS(status)) {
        *outStep = 7;
        status = PcRegisterSubdevice(DeviceObject, (PWSTR)topoName, topoPort);
    }
    if (NT_SUCCESS(status)) {
        *outStep = 8;
        status = PcRegisterPhysicalConnection(DeviceObject, topoPort, 1, wavePort, 1);
    }

    waveMini->Release();
    topoMini->Release();
    wavePort->Release();
    topoPort->Release();
    return status;
}

// {8E4C7A10-3F21-4B89-9D4E-12A345B67806}
DEFINE_GUID(GUID_MIXXYVOX_CONTROL_CLASS,
    0x8e4c7a10, 0x3f21, 0x4b89, 0x9d, 0x4e, 0x12, 0xa3, 0x45, 0xb6, 0x78, 0x06);

static VOID EnsureControlDevice(PDRIVER_OBJECT DriverObject)
{
    if (g_ControlDevice || !DriverObject) {
        return;
    }
    UNICODE_STRING ntName, dosName, sddl;
    RtlInitUnicodeString(&ntName, MIXXYVOX_VAD_NT_DEVICE_NAME);
    RtlInitUnicodeString(&dosName, MIXXYVOX_VAD_DOS_DEVICE_NAME);
    // Allow SYSTEM & Admins full access, and interactive Users Read/Write access to \\.\MixxyVoxVad
    RtlInitUnicodeString(&sddl, L"D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;WD)");

    PDEVICE_OBJECT dev = NULL;
    NTSTATUS status = IoCreateDeviceSecure(
        DriverObject,
        0,
        &ntName,
        FILE_DEVICE_MIXXYVOX,
        FILE_DEVICE_SECURE_OPEN,
        FALSE,
        &sddl,
        &GUID_MIXXYVOX_CONTROL_CLASS,
        &dev
    );
    if (NT_SUCCESS(status) && dev) {
        dev->Flags &= ~DO_DEVICE_INITIALIZING;
        status = IoCreateSymbolicLink(&dosName, &ntName);
        if (NT_SUCCESS(status)) {
            if (InterlockedCompareExchangePointer((PVOID*)&g_ControlDevice, dev, NULL) != NULL) {
                IoDeleteSymbolicLink(&dosName);
                IoDeleteDevice(dev);
            }
        } else {
            IoDeleteDevice(dev);
        }
    }
}

static NTSTATUS StartDevice(PDEVICE_OBJECT DeviceObject, PIRP Irp, PRESOURCELIST ResourceList)
{
    ULONG slotIndex = (ULONG)(InterlockedIncrement(&g_NextSlotIndex) - 1);
    if (slotIndex >= MIXXYVOX_MAX_INSTANCES) {
        return STATUS_INSUFFICIENT_RESOURCES;
    }

    // Read persisted MixxyVoxSlotId if present, otherwise store the assigned slotIndex
    PDEVICE_OBJECT pdo = NULL;
    HANDLE hDevKey = NULL;
    if (NT_SUCCESS(PcGetPhysicalDeviceObject(DeviceObject, &pdo)) && pdo) {
        if (NT_SUCCESS(IoOpenDeviceRegistryKey(pdo, PLUGPLAY_REGKEY_DEVICE, KEY_ALL_ACCESS, &hDevKey))) {
            UNICODE_STRING valName;
            RtlInitUnicodeString(&valName, L"MixxyVoxSlotId");
            UCHAR buf[sizeof(KEY_VALUE_PARTIAL_INFORMATION) + sizeof(ULONG)] = { 0 };
            ULONG resLen = 0;
            if (NT_SUCCESS(ZwQueryValueKey(hDevKey, &valName, KeyValuePartialInformation, buf, sizeof(buf), &resLen))) {
                PKEY_VALUE_PARTIAL_INFORMATION info = (PKEY_VALUE_PARTIAL_INFORMATION)buf;
                if (info->Type == REG_DWORD && info->DataLength == sizeof(ULONG)) {
                    ULONG saved = *(ULONG*)info->Data;
                    if (saved < MIXXYVOX_MAX_INSTANCES) {
                        slotIndex = saved;
                    }
                }
            } else {
                ZwSetValueKey(hDevKey, &valName, 0, REG_DWORD, &slotIndex, sizeof(ULONG));
            }
        }
    }

    PRESOURCELIST useResList = ResourceList;
    PRESOURCELIST emptyResList = NULL;
    ULONG step = 0;
    NTSTATUS st = STATUS_SUCCESS;
    if (!useResList) {
        CM_RESOURCE_LIST emptyCm;
        RtlZeroMemory(&emptyCm, sizeof(emptyCm));
        st = PcNewResourceList(&emptyResList, NULL, PagedPool, &emptyCm, &emptyCm);
        if (NT_SUCCESS(st)) {
            useResList = emptyResList;
        }
    }

    if (NT_SUCCESS(st)) {
        st = EnsureSlotBuffer(slotIndex);
    }
    if (NT_SUCCESS(st)) {
        st = InstallSubdevicePair(DeviceObject, Irp, useResList, slotIndex, L"WaveMic", L"TopoMic", &step);
    }

    if (NT_SUCCESS(st)) {
        EnsureControlDevice(DeviceObject->DriverObject);
    }

    if (emptyResList) {
        emptyResList->Release();
    }
    if (hDevKey) {
        if (!NT_SUCCESS(st)) {
            UNICODE_STRING errName, stepName;
            RtlInitUnicodeString(&errName, L"MixxyVoxLastError");
            RtlInitUnicodeString(&stepName, L"MixxyVoxLastStep");
            ULONG errVal = (ULONG)st;
            ZwSetValueKey(hDevKey, &errName, 0, REG_DWORD, &errVal, sizeof(ULONG));
            ZwSetValueKey(hDevKey, &stepName, 0, REG_DWORD, &step, sizeof(ULONG));
        }
        ZwClose(hDevKey);
    }
    return st;
}

static NTSTATUS AddDevice(PDRIVER_OBJECT DriverObject, PDEVICE_OBJECT PhysicalDeviceObject)
{
    return PcAddAdapterDevice(DriverObject, PhysicalDeviceObject, StartDevice, 2, 0);
}

static VOID DriverUnload(PDRIVER_OBJECT DriverObject)
{
    if (g_ControlDevice) {
        UNICODE_STRING dosName;
        RtlInitUnicodeString(&dosName, MIXXYVOX_VAD_DOS_DEVICE_NAME);
        IoDeleteSymbolicLink(&dosName);
        IoDeleteDevice(g_ControlDevice);
        g_ControlDevice = NULL;
    }
    FreeGlobalSlots();
    if (g_PcUnload) {
        g_PcUnload(DriverObject);
    }
}

extern "C" NTSTATUS DriverEntry(PDRIVER_OBJECT DriverObject, PUNICODE_STRING RegistryPathName)
{
    InitGlobalSlots();

    NTSTATUS status = PcInitializeAdapterDriver(DriverObject, RegistryPathName, AddDevice);
    if (!NT_SUCCESS(status)) {
        FreeGlobalSlots();
        return status;
    }

    g_PcCreate = DriverObject->MajorFunction[IRP_MJ_CREATE];
    g_PcClose = DriverObject->MajorFunction[IRP_MJ_CLOSE];
    g_PcDeviceControl = DriverObject->MajorFunction[IRP_MJ_DEVICE_CONTROL];
    g_PcUnload = DriverObject->DriverUnload;

    DriverObject->MajorFunction[IRP_MJ_CREATE] = ControlCreateClose;
    DriverObject->MajorFunction[IRP_MJ_CLOSE] = ControlCreateClose;
    DriverObject->MajorFunction[IRP_MJ_DEVICE_CONTROL] = ControlDeviceControl;
    DriverObject->DriverUnload = DriverUnload;

    return STATUS_SUCCESS;
}
