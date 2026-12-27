#pragma once
#include <ksproxy.h>
#include <sddl.h>

extern "C" void *kiyo_focus_begin(void *, bool (*)(void *, int, int), int);
extern "C" bool kiyo_focus_frame(void *, const BYTE *, UINT32, UINT32);
extern "C" void kiyo_focus_finish(void *);

namespace kiyo
{
struct AutoFocus
{
    ComPtr<IKsControl> lens;
    void *scan = nullptr;
    HANDLE busy = nullptr;
    ULONGLONG start = 0, next = 0;
    bool pending = false, overridden = false;
    LONG last = 0, mode = 1;

    bool property(LONG &value, LONG &flags, bool write)
    {
        KSPROPERTY_CAMERACONTROL_S r{};
        r.Property.Set = PROPSETID_VIDCAP_CAMERACONTROL;
        r.Property.Id = KSPROPERTY_CAMERACONTROL_FOCUS;
        r.Property.Flags = write ? KSPROPERTY_TYPE_SET : KSPROPERTY_TYPE_GET;
        r.Value = value;
        r.Flags = flags;
        ULONG bytes = 0;
        if (FAILED(lens->KsProperty(&r.Property, sizeof(r), &r, sizeof(r), &bytes)))
            return false;
        if (!write)
        {
            if (bytes < sizeof(r))
                return false;
            value = r.Value;
            flags = r.Flags;
        }
        return true;
    }
    static bool control(void *ctx, int target, int requested)
    {
        auto &self = *static_cast<AutoFocus *>(ctx);
        LONG value = 0, flags = 0;
        if (!requested)
            return self.property(value, flags, false) && flags == 1;
        if (self.overridden)
            return false;
        // Respect new manual values even if the switch happened mid-sweep.
        if (self.property(value, flags, false) &&
            (flags != self.mode || (flags == 2 && value != self.last)))
        {
            self.overridden = true;
            return false;
        }
        value = target;
        flags = requested;
        if (!self.property(value, flags, true))
            return false;
        self.mode = requested;
        self.last = target;
        return true;
    }
    void arm(IMFMediaSource *input)
    {
        pending = SUCCEEDED(input->QueryInterface(IID_PPV_ARGS(&lens)));
        start = next = 0;
        mode = 1;
        overridden = false;
    }
    void close()
    {
        if (scan)
            kiyo_focus_finish(scan);
        scan = nullptr;
        pending = false;
        lens.Reset();
        if (busy)
            CloseHandle(busy);
        busy = nullptr;
    }
    bool due(ULONGLONG now)
    {
        if (!pending)
            return false;
        if (!start)
        {
            start = now;
            next = now + 600;
        }
        return now >= next;
    }
    void frame(const BYTE *pixels, UINT32 width, UINT32 height, ULONGLONG now)
    {
        if (!scan)
        {
            LONG value = 0, flags = 0;
            if (!property(value, flags, false) || flags != 1)
            {
                close();
                return;
            }
            scan = kiyo_focus_begin(this, control, value);
            if (!scan)
            {
                close();
                return;
            }
            PSECURITY_DESCRIPTOR sd = nullptr;
            if (ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    L"D:P(A;;GA;;;LS)(A;;GA;;;SY)(A;;0x00100000;;;BA)", SDDL_REVISION_1, &sd, nullptr))
            {
                SECURITY_ATTRIBUTES sa{sizeof(sa), sd, FALSE};
                busy = CreateEventW(&sa, TRUE, TRUE, LR"(Global\MyDevicesKiyoAutoFocus-0E03)");
                LocalFree(sd);
            }
        }
        next = now + 26;
        if (kiyo_focus_frame(scan, pixels, width, height) || overridden)
            close();
    }
};
} // namespace kiyo