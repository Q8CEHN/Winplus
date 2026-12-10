//! 剪贴板位图（CF_DIB / CF_DIBV5）的宽松解码，作为 `clipboard_rs` 图片读取失败时的兜底。
//!
//! 部分程序放进剪贴板的位图与 `image` 库 BMP 解码器的预期不完全一致
//! （BI_BITFIELDS 掩码位置、数据长度比头部声明短等），会报 "failed to fill whole buffer"，
//! 导致这次复制整条丢失。这里自己按头部解析 16/24/32 位位图：
//! - 像素起点优先按「数据尾部 = 像素区」推算，兼容掩码多放/少放 12 字节的情况；
//! - 数据被截断时只解码实际存在的行，缺失部分留透明，而不是整张放弃。

const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;
const BI_ALPHABITFIELDS: u32 = 6;
const MAX_SIDE: u32 = 32_768;
const MAX_PIXELS: u64 = 200_000_000;

/// 解码后的 RGBA 图像。
pub struct DecodedDib {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

fn u16_at(data: &[u8], offset: usize) -> Option<u16> {
    data.get(offset..offset + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    data.get(offset..offset + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn i32_at(data: &[u8], offset: usize) -> Option<i32> {
    u32_at(data, offset).map(|v| v as i32)
}

/// 按掩码取出一个通道并缩放到 0..=255。
fn channel(value: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let bits = (mask >> shift).count_ones();
    let raw = (value & mask) >> shift;
    if bits >= 8 {
        (raw >> (bits - 8)) as u8
    } else {
        let max = (1u32 << bits) - 1;
        ((raw * 255 + max / 2) / max) as u8
    }
}

/// 解码不带 14 字节文件头的 DIB（剪贴板里的 CF_DIB / CF_DIBV5 原始数据）。
pub fn decode(data: &[u8]) -> Option<DecodedDib> {
    let header_size = u32_at(data, 0)? as usize;
    if header_size < 40 || header_size > data.len() {
        return None;
    }
    let width_raw = i32_at(data, 4)?;
    let height_raw = i32_at(data, 8)?;
    let bit_count = u16_at(data, 14)? as u32;
    let compression = u32_at(data, 16)?;
    let colors_used = u32_at(data, 32)? as usize;

    if width_raw <= 0 || height_raw == 0 {
        return None;
    }
    let width = width_raw as u32;
    let height = height_raw.unsigned_abs();
    let top_down = height_raw < 0;
    if width > MAX_SIDE || height > MAX_SIDE || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return None;
    }
    if !matches!(bit_count, 16 | 24 | 32) {
        return None;
    }

    // 掩码：V4/V5 头里自带；40 字节头 + BITFIELDS 时紧跟在头后面。
    let mut header_end = header_size;
    let (mut r_mask, mut g_mask, mut b_mask, mut a_mask) = match bit_count {
        16 => (0x7C00, 0x03E0, 0x001F, 0),
        _ => (0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0),
    };
    match compression {
        BI_RGB => {}
        BI_BITFIELDS | BI_ALPHABITFIELDS => {
            if bit_count == 24 {
                return None;
            }
            if header_size >= 52 {
                r_mask = u32_at(data, 40)?;
                g_mask = u32_at(data, 44)?;
                b_mask = u32_at(data, 48)?;
                if header_size >= 56 {
                    a_mask = u32_at(data, 52)?;
                }
            } else {
                r_mask = u32_at(data, header_size)?;
                g_mask = u32_at(data, header_size + 4)?;
                b_mask = u32_at(data, header_size + 8)?;
                header_end += 12;
                if compression == BI_ALPHABITFIELDS {
                    a_mask = u32_at(data, header_size + 12)?;
                    header_end += 4;
                }
            }
        }
        _ => return None,
    }
    // 16/24/32 位一般没有调色板，但允许 biClrUsed 声明的颜色表占位。
    header_end += colors_used.min(256) * 4;

    // V5 头可能在像素后面附带 ICC 配置文件：像素区到它为止。
    let mut data_end = data.len();
    if header_size >= 124 {
        let profile_offset = u32_at(data, 112)? as usize;
        let profile_size = u32_at(data, 116)? as usize;
        if profile_size > 0 && profile_offset > header_end && profile_offset < data_end {
            data_end = profile_offset;
        }
    }

    let bytes_per_pixel = (bit_count / 8) as usize;
    let stride = (width as usize * bit_count as usize).div_ceil(32) * 4;
    let expected = stride.checked_mul(height as usize)?;

    // 像素区起点：数据够长时按「尾部对齐」推算（兼容掩码多出/缺少的 12 字节），否则从头部之后开始。
    let pixel_start = if data_end >= header_end + expected {
        data_end - expected
    } else if data_end > header_end {
        header_end
    } else {
        return None;
    };
    let pixels = &data[pixel_start..data_end];

    let use_alpha = a_mask != 0 || (bit_count == 32 && compression == BI_RGB);
    let effective_a_mask = if a_mask != 0 {
        a_mask
    } else if bit_count == 32 && compression == BI_RGB {
        0xFF00_0000
    } else {
        0
    };

    let mut rgba = vec![0u8; width as usize * height as usize * 4];
    let mut any_alpha = false;
    let rows_available = (pixels.len() / stride).min(height as usize);
    for src_row in 0..rows_available {
        let dst_row = if top_down {
            src_row
        } else {
            height as usize - 1 - src_row
        };
        let row = &pixels[src_row * stride..src_row * stride + stride];
        for x in 0..width as usize {
            let px = &row[x * bytes_per_pixel..x * bytes_per_pixel + bytes_per_pixel];
            let value = match bytes_per_pixel {
                2 => u32::from(u16::from_le_bytes([px[0], px[1]])),
                3 => u32::from_le_bytes([px[0], px[1], px[2], 0]),
                _ => u32::from_le_bytes([px[0], px[1], px[2], px[3]]),
            };
            let out = (dst_row * width as usize + x) * 4;
            rgba[out] = channel(value, r_mask);
            rgba[out + 1] = channel(value, g_mask);
            rgba[out + 2] = channel(value, b_mask);
            let alpha = if use_alpha {
                channel(value, effective_a_mask)
            } else {
                255
            };
            if alpha != 0 {
                any_alpha = true;
            }
            rgba[out + 3] = alpha;
        }
    }
    if rows_available == 0 {
        return None;
    }

    // 32 位 BI_RGB 的第 4 字节通常是 0（无意义），整张都为 0 时按不透明处理。
    if use_alpha && !any_alpha {
        for row in 0..rows_available {
            let dst_row = if top_down {
                row
            } else {
                height as usize - 1 - row
            };
            let start = dst_row * width as usize * 4;
            for px in rgba[start..start + width as usize * 4].chunks_exact_mut(4) {
                px[3] = 255;
            }
        }
    }

    Some(DecodedDib {
        width,
        height,
        rgba,
    })
}

/// 把解码结果编码为 PNG 字节。
pub fn to_png(image: &DecodedDib) -> Option<Vec<u8>> {
    use image::ImageEncoder;
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(
            &image.rgba,
            image.width,
            image.height,
            image::ExtendedColorType::Rgba8,
        )
        .ok()?;
    Some(out)
}

/// 直接从 Windows 剪贴板取 CF_DIBV5 / CF_DIB 原始数据（优先 V5，失败再试普通 DIB）。
#[cfg(target_os = "windows")]
pub fn read_clipboard_formats() -> Vec<Vec<u8>> {
    use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    };
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    const CF_DIB: u32 = 8;
    const CF_DIBV5: u32 = 17;

    let mut opened = false;
    for _ in 0..5 {
        if unsafe { OpenClipboard(HWND(0)) }.is_ok() {
            opened = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    if !opened {
        return Vec::new();
    }

    let mut results = Vec::new();
    for format in [CF_DIBV5, CF_DIB] {
        if unsafe { IsClipboardFormatAvailable(format) }.is_err() {
            continue;
        }
        let Ok(handle): windows::core::Result<HANDLE> = (unsafe { GetClipboardData(format) })
        else {
            continue;
        };
        let global = HGLOBAL(handle.0 as *mut core::ffi::c_void);
        unsafe {
            let size = GlobalSize(global);
            let ptr = GlobalLock(global) as *const u8;
            if !ptr.is_null() && size > 0 {
                results.push(std::slice::from_raw_parts(ptr, size).to_vec());
            }
            let _ = GlobalUnlock(global);
        }
    }
    unsafe {
        let _ = CloseClipboard();
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(size: u32, w: i32, h: i32, bpp: u16, compression: u32) -> Vec<u8> {
        let mut d = vec![0u8; size as usize];
        d[0..4].copy_from_slice(&size.to_le_bytes());
        d[4..8].copy_from_slice(&w.to_le_bytes());
        d[8..12].copy_from_slice(&h.to_le_bytes());
        d[12..14].copy_from_slice(&1u16.to_le_bytes());
        d[14..16].copy_from_slice(&bpp.to_le_bytes());
        d[16..20].copy_from_slice(&compression.to_le_bytes());
        d
    }

    #[test]
    fn decodes_bottom_up_32bit_rgb_as_opaque() {
        let mut d = header(40, 2, 2, 32, BI_RGB);
        // 底行（先存）：蓝、绿；顶行：红、白。第 4 字节全 0。
        d.extend_from_slice(&[255, 0, 0, 0, 0, 255, 0, 0]);
        d.extend_from_slice(&[0, 0, 255, 0, 255, 255, 255, 0]);
        let img = decode(&d).unwrap();
        assert_eq!((img.width, img.height), (2, 2));
        assert_eq!(&img.rgba[0..4], &[255, 0, 0, 255]); // 左上红
        assert_eq!(&img.rgba[8..12], &[0, 0, 255, 255]); // 左下蓝
    }

    #[test]
    fn handles_bitfields_masks_after_v5_header() {
        // V5 头 + BITFIELDS，且像素前多塞了 12 字节掩码（常见的不规范写法）。
        let mut d = header(124, 1, 1, 32, BI_BITFIELDS);
        d[40..44].copy_from_slice(&0x00FF_0000u32.to_le_bytes());
        d[44..48].copy_from_slice(&0x0000_FF00u32.to_le_bytes());
        d[48..52].copy_from_slice(&0x0000_00FFu32.to_le_bytes());
        d[52..56].copy_from_slice(&0xFF00_0000u32.to_le_bytes());
        d.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        d.extend_from_slice(&[10, 20, 30, 128]);
        let img = decode(&d).unwrap();
        assert_eq!(&img.rgba, &[30, 20, 10, 128]);
    }

    #[test]
    fn truncated_data_keeps_available_rows() {
        let mut d = header(40, 1, -3, 24, BI_RGB); // top-down，3 行
        d.extend_from_slice(&[1, 2, 3, 0]); // 只有第 1 行（行宽补齐到 4 字节）
        let img = decode(&d).unwrap();
        assert_eq!(&img.rgba[0..4], &[3, 2, 1, 255]);
        assert_eq!(&img.rgba[4..8], &[0, 0, 0, 0]);
    }

    #[test]
    fn rejects_garbage() {
        assert!(decode(&[1, 2, 3]).is_none());
        assert!(decode(&header(40, 0, 1, 32, BI_RGB)).is_none());
        assert!(decode(&header(40, 1, 1, 8, BI_RGB)).is_none());
    }

    #[test]
    fn png_roundtrip_has_signature() {
        let mut d = header(40, 1, 1, 24, BI_RGB);
        d.extend_from_slice(&[0, 0, 255, 0]);
        let png = to_png(&decode(&d).unwrap()).unwrap();
        assert_eq!(&png[..4], &[0x89, b'P', b'N', b'G']);
    }
}
