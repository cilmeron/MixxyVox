#pragma once

#ifdef _KERNEL_MODE
#include <ntddk.h>
#include <portcls.h>
#include <stdunk.h>
#include <ksdebug.h>
#else
#include <windows.h>
#include <winioctl.h>
#endif

// Shared user-mode / kernel-mode interface for MixxyVox Virtual Audio Driver
// Supports dynamic multi-instance virtual recording devices (1 PnP devnode = 1 Virtual Mic).
#define MIXXYVOX_VAD_DOS_DEVICE_NAME   L"\\DosDevices\\MixxyVoxVad"
#define MIXXYVOX_VAD_NT_DEVICE_NAME    L"\\Device\\MixxyVoxVad"
#define MIXXYVOX_VAD_USER_PATH         L"\\\\.\\MixxyVoxVad"

#define MIXXYVOX_MAX_INSTANCES         64
#define MIXXYVOX_SAMPLE_RATE           48000
#define MIXXYVOX_CHANNELS              2
#define MIXXYVOX_BITS_PER_SAMPLE       16
#define MIXXYVOX_BLOCK_ALIGN           (MIXXYVOX_CHANNELS * (MIXXYVOX_BITS_PER_SAMPLE / 8))
#define MIXXYVOX_RING_FRAMES           48000
#define MIXXYVOX_RING_BYTES            (MIXXYVOX_RING_FRAMES * MIXXYVOX_BLOCK_ALIGN)

#define FILE_DEVICE_MIXXYVOX           0x8000

// Write stereo 16-bit 48kHz PCM frames into a virtual mic instance
#define IOCTL_MIXXYVOX_WRITE_AUDIO \
    CTL_CODE(FILE_DEVICE_MIXXYVOX, 0x801, METHOD_BUFFERED, FILE_WRITE_DATA)

// Clear / silence a virtual mic instance's ring buffer
#define IOCTL_MIXXYVOX_CLEAR_SLOT \
    CTL_CODE(FILE_DEVICE_MIXXYVOX, 0x802, METHOD_BUFFERED, FILE_WRITE_DATA)

// Query driver version & active instance count
#define IOCTL_MIXXYVOX_GET_STATUS \
    CTL_CODE(FILE_DEVICE_MIXXYVOX, 0x803, METHOD_BUFFERED, FILE_READ_DATA)

#pragma pack(push, 1)
typedef struct _MIXXYVOX_WRITE_HEADER {
    ULONG SlotIndex;    // Instance ID (0 .. MIXXYVOX_MAX_INSTANCES - 1)
    ULONG FrameCount;   // Number of stereo 16-bit frames following this header
} MIXXYVOX_WRITE_HEADER, *PMIXXYVOX_WRITE_HEADER;

typedef struct _MIXXYVOX_CLEAR_REQ {
    ULONG SlotIndex;
} MIXXYVOX_CLEAR_REQ, *PMIXXYVOX_CLEAR_REQ;

typedef struct _MIXXYVOX_STATUS_RESP {
    ULONG Version;              // 0x00020000 (dynamic multi-instance)
    ULONG MaxSlots;             // MIXXYVOX_MAX_INSTANCES
    ULONG ActiveInstanceCount;  // Number of registered PnP instances
    ULONG StreamingMaskLow;     // Bitmask of instances 0..31 currently streaming
    ULONG StreamingMaskHigh;    // Bitmask of instances 32..63 currently streaming
} MIXXYVOX_STATUS_RESP, *PMIXXYVOX_STATUS_RESP;
#pragma pack(pop)
