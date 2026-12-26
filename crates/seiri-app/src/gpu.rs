//! Best-effort primary DXGI adapter name for the startup log.
//! The GPUI window itself is rendered with the D3D11 backend from `rf-gpui`.

#[expect(
    unsafe_code,
    reason = "DXGI EnumAdapters1 has no safe wrapper; pointers are dropped with the COM interfaces"
)]
pub fn adapter_name() -> Option<String> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1};
    // SAFETY: CreateDXGIFactory1 / EnumAdapters1 / GetDesc1 are the documented DXGI
    // enumeration calls. The adapter and factory are released when these COM pointers drop.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let adapter: IDXGIAdapter1 = factory.EnumAdapters1(0).ok()?;
        let desc = adapter.GetDesc1().ok()?;
        let wide = desc.Description;
        let end = wide
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(wide.len());
        let name = String::from_utf16_lossy(&wide[..end]).trim().to_string();
        if name.is_empty() { None } else { Some(name) }
    }
}
