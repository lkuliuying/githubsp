use githubsp_lib::installer::{GpuInfo, HostHardware};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
};
use windows_sys::Win32::System::SystemInformation::{
    GetNativeSystemInfo, PROCESSOR_ARCHITECTURE_ARM64, SYSTEM_INFO,
};

pub fn detect_host_hardware() -> HostHardware {
    let mut host = HostHardware::detect();
    let mut info = SYSTEM_INFO::default();
    // 仿真运行时也按原生架构推荐附件。
    unsafe {
        GetNativeSystemInfo(&mut info);
        host.arch =
            if info.Anonymous.Anonymous.wProcessorArchitecture == PROCESSOR_ARCHITECTURE_ARM64 {
                "arm64"
            } else {
                "x64"
            }
            .into();
    }
    host.gpus
        .retain(|g| !g.name.contains("Microsoft Basic Render Driver"));
    for gpu in &mut host.gpus {
        if gpu.vendor == "unknown" {
            gpu.vendor = "Other".into();
        }
    }
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return host;
    };
    let mut gpus = Vec::new();
    for i in 0..64 {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(i) }) else {
            break;
        };
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        let name = String::from_utf16_lossy(&desc.Description)
            .trim_end_matches('\0')
            .trim()
            .to_owned();
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0
            || name.is_empty()
            || name.contains("Microsoft Basic Render Driver")
        {
            continue;
        }
        gpus.push(GpuInfo {
            name,
            vendor: match desc.VendorId {
                0x10de => "NVIDIA",
                0x1002 | 0x1022 => "AMD",
                0x8086 => "Intel",
                _ => "Other",
            }
            .into(),
            vram_mb: Some((desc.DedicatedVideoMemory >> 20) as u64),
        });
    }
    if !gpus.is_empty() {
        host.gpus = gpus;
    }
    host
}

#[test]
fn detects_windows_hardware_even_without_a_discrete_gpu() {
    let host = detect_host_hardware();
    assert!(matches!(host.arch.as_str(), "x64" | "arm64"));
    for gpu in host.gpus {
        assert!(!gpu.name.is_empty() && !gpu.name.contains("Microsoft Basic Render Driver"));
        assert!(matches!(
            gpu.vendor.as_str(),
            "NVIDIA" | "AMD" | "Intel" | "Other"
        ));
    }
}
