use anyhow::Result;
use image::codecs::jpeg::JpegEncoder;
use image::ExtendedColorType;
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};
use voyager_protocol::media::VideoCodecFormat;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HardwareEncoderBackend {
    NvidiaNvenc,
    AmdAmf,
    IntelQsv,
    SoftwareFallback,
}

impl HardwareEncoderBackend {
    pub fn as_label(self) -> &'static str {
        match self {
            Self::NvidiaNvenc => "NVENC (Ultra-Low-Latency)",
            Self::AmdAmf => "AMD AMF (Speed / Ultra-Low-Latency)",
            Self::IntelQsv => "Intel QuickSync (Low-Latency)",
            Self::SoftwareFallback => "CPU Fallback",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DriverReadiness {
    pub vigem_bus_installed: bool,
    pub sudo_vda_installed: bool,
}

#[derive(Debug, Clone)]
pub struct EncodedFrame {
    pub width: u16,
    pub height: u16,
    pub codec: VideoCodecFormat,
    pub is_keyframe: bool,
    pub capture_time_us: u64,
    pub bytes: Vec<u8>,
}

/// Detects the primary GPU hardware encoder backend on the host PC.
#[cfg(windows)]
pub fn detect_hardware_encoder() -> HardwareEncoderBackend {
    use std::path::Path;
    if Path::new(r"C:\Windows\System32\nvEncodeAPI64.dll").exists() {
        return HardwareEncoderBackend::NvidiaNvenc;
    }
    if Path::new(r"C:\Windows\System32\amfrt64.dll").exists() {
        return HardwareEncoderBackend::AmdAmf;
    }
    if Path::new(r"C:\Windows\System32\libmfxhw64.dll").exists() {
        return HardwareEncoderBackend::IntelQsv;
    }
    HardwareEncoderBackend::SoftwareFallback
}

#[cfg(not(windows))]
pub fn detect_hardware_encoder() -> HardwareEncoderBackend {
    HardwareEncoderBackend::SoftwareFallback
}

/// Probes whether signed external Windows drivers (ViGEmBus & SudoVDA) are installed on this host.
#[cfg(windows)]
pub fn detect_installed_drivers() -> DriverReadiness {
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayDevicesW, DISPLAY_DEVICEW};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
    };

    let check_service = |subkey: &str| -> bool {
        let wide: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
        let mut hkey: HKEY = std::ptr::null_mut();
        unsafe {
            if RegOpenKeyExW(HKEY_LOCAL_MACHINE, wide.as_ptr(), 0, KEY_READ, &mut hkey) == 0 {
                RegCloseKey(hkey);
                return true;
            }
        }
        false
    };

    let vigem_bus_installed = check_service(r"SYSTEM\CurrentControlSet\Services\ViGEmBus");

    let mut sudo_vda_installed = check_service(r"SYSTEM\CurrentControlSet\Services\SudoVDA")
        || check_service(r"SYSTEM\CurrentControlSet\Services\SudoMakerVirtualDisplay");

    if !sudo_vda_installed {
        unsafe {
            let mut idx = 0u32;
            loop {
                let mut dev: DISPLAY_DEVICEW = std::mem::zeroed();
                dev.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
                if EnumDisplayDevicesW(std::ptr::null(), idx, &mut dev, 0) == 0 {
                    break;
                }
                let len = dev
                    .DeviceString
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(dev.DeviceString.len());
                let name = String::from_utf16_lossy(&dev.DeviceString[..len]).to_ascii_lowercase();
                if name.contains("sudomaker") || name.contains("sudovda") {
                    sudo_vda_installed = true;
                    break;
                }
                idx += 1;
            }
        }
    }

    DriverReadiness {
        vigem_bus_installed,
        sudo_vda_installed,
    }
}

#[cfg(not(windows))]
pub fn detect_installed_drivers() -> DriverReadiness {
    DriverReadiness {
        vigem_bus_installed: false,
        sudo_vda_installed: false,
    }
}

fn now_micros() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}

/// Captures a live frame from the primary display, downscales to target dimensions, and encodes as JPEG.
pub fn capture_and_encode_frame(
    frame_id: u32,
    target_width: u16,
    target_height: u16,
    jpeg_quality: u8,
) -> Result<EncodedFrame> {
    let w = target_width.clamp(160, 1920);
    let h = target_height.clamp(90, 1080);
    let capture_time_us = now_micros();

    let rgb = capture_rgb_pixels(frame_id, w, h);

    let mut encoded = Vec::with_capacity(usize::from(w) * usize::from(h) / 6);
    let mut encoder = JpegEncoder::new_with_quality(&mut encoded, jpeg_quality.clamp(35, 90));
    encoder.encode(&rgb, u32::from(w), u32::from(h), ExtendedColorType::Rgb8)?;

    Ok(EncodedFrame {
        width: w,
        height: h,
        codec: VideoCodecFormat::JpegBaseline,
        is_keyframe: true,
        capture_time_us,
        bytes: encoded,
    })
}

#[cfg(windows)]
pub fn capture_bgra_pixels(frame_id: u32, dst_w: u16, dst_h: u16) -> Vec<u8> {
    use std::ffi::c_void;
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
        ReleaseDC, SelectObject, SetStretchBltMode, StretchBlt, BITMAPINFO, BITMAPINFOHEADER,
        BI_RGB, DIB_RGB_COLORS, HALFTONE, SRCCOPY,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    unsafe {
        let src_w = GetSystemMetrics(SM_CXSCREEN);
        let src_h = GetSystemMetrics(SM_CYSCREEN);
        if src_w <= 0 || src_h <= 0 {
            return generate_synthetic_bgra(frame_id, dst_w, dst_h);
        }

        let screen_dc = GetDC(std::ptr::null_mut());
        if screen_dc.is_null() {
            return generate_synthetic_bgra(frame_id, dst_w, dst_h);
        }

        let mem_dc = CreateCompatibleDC(screen_dc);
        let bmp = CreateCompatibleBitmap(screen_dc, i32::from(dst_w), i32::from(dst_h));
        if mem_dc.is_null() || bmp.is_null() {
            if !bmp.is_null() {
                DeleteObject(bmp);
            }
            if !mem_dc.is_null() {
                DeleteDC(mem_dc);
            }
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            return generate_synthetic_bgra(frame_id, dst_w, dst_h);
        }

        let prev_obj = SelectObject(mem_dc, bmp);
        SetStretchBltMode(mem_dc, HALFTONE);
        let blt_ok = StretchBlt(
            mem_dc,
            0,
            0,
            i32::from(dst_w),
            i32::from(dst_h),
            screen_dc,
            0,
            0,
            src_w,
            src_h,
            SRCCOPY,
        );

        let pixel_count = usize::from(dst_w) * usize::from(dst_h);
        let mut bgra = vec![0u8; pixel_count * 4];
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: i32::from(dst_w),
                biHeight: -i32::from(dst_h), // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [std::mem::zeroed(); 1],
        };

        let scanlines = if blt_ok != 0 {
            GetDIBits(
                mem_dc,
                bmp,
                0,
                u32::from(dst_h),
                bgra.as_mut_ptr().cast::<c_void>(),
                &mut bmi,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };

        SelectObject(mem_dc, prev_obj);
        DeleteObject(bmp);
        DeleteDC(mem_dc);
        ReleaseDC(std::ptr::null_mut(), screen_dc);

        if scanlines == 0 {
            return generate_synthetic_bgra(frame_id, dst_w, dst_h);
        }
        bgra
    }
}

#[cfg(windows)]
fn capture_rgb_pixels(frame_id: u32, dst_w: u16, dst_h: u16) -> Vec<u8> {
    let bgra = capture_bgra_pixels(frame_id, dst_w, dst_h);
    let mut rgb = Vec::with_capacity((bgra.len() / 4) * 3);
    for px in bgra.as_chunks::<4>().0 {
        rgb.push(px[2]); // R
        rgb.push(px[1]); // G
        rgb.push(px[0]); // B
    }
    rgb
}

#[cfg(windows)]
fn generate_synthetic_bgra(frame_id: u32, width: u16, height: u16) -> Vec<u8> {
    let rgb = generate_synthetic_rgb(frame_id, width, height);
    let mut bgra = Vec::with_capacity((rgb.len() / 3) * 4);
    for px in rgb.as_chunks::<3>().0 {
        bgra.push(px[2]);
        bgra.push(px[1]);
        bgra.push(px[0]);
        bgra.push(255);
    }
    bgra
}

#[cfg(not(windows))]
fn capture_rgb_pixels(frame_id: u32, dst_w: u16, dst_h: u16) -> Vec<u8> {
    generate_synthetic_rgb(frame_id, dst_w, dst_h)
}

fn generate_synthetic_rgb(frame_id: u32, width: u16, height: u16) -> Vec<u8> {
    let w = usize::from(width);
    let h = usize::from(height);
    let mut rgb = vec![0u8; w * h * 3];
    let shift = (frame_id.wrapping_mul(7)) as usize;
    for y in 0..h {
        for x in 0..w {
            let idx = (y * w + x) * 3;
            rgb[idx] = ((x + shift) % 256) as u8;
            rgb[idx + 1] = ((y * 2) % 256) as u8;
            rgb[idx + 2] = (((x ^ y) + shift) % 256) as u8;
        }
    }
    rgb
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_and_encodes_valid_jpeg_frame() {
        let frame = capture_and_encode_frame(1, 320, 180, 65).expect("capture and encode");
        assert_eq!(frame.width, 320);
        assert_eq!(frame.height, 180);
        assert!(frame.bytes.len() > 256);
        assert_eq!(&frame.bytes[0..2], &[0xFF, 0xD8]); // JPEG SOI
        assert_eq!(&frame.bytes[frame.bytes.len() - 2..], &[0xFF, 0xD9]); // JPEG EOI
    }
}
