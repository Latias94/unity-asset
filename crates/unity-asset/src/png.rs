use crate::{Error, Result};
use std::io::Read;

fn inflate(data: &[u8], expected: usize) -> Result<Vec<u8>> {
    if data.len() < 6
        || data[0] & 15 != 8
        || data[1] & 32 != 0
        || !u16::from_be_bytes([data[0], data[1]]).is_multiple_of(31)
        || expected > 1 << 29
    {
        return Err(Error::invalid_data("invalid or oversized PNG stream"));
    }
    let payload = &data[2..data.len() - 4];
    let mut header = [0u8; 30];
    header[..10].copy_from_slice(b"PK\x03\x04\x14\0\0\0\x08\0");
    header[18..22].copy_from_slice(
        &u32::try_from(payload.len())
            .map_err(|_| Error::invalid_data("oversized IDAT"))?
            .to_le_bytes(),
    );
    header[22..26].copy_from_slice(&(expected as u32).to_le_bytes());
    let mut stream = header.as_slice().chain(payload);
    let options = zip::read::ZipReadOptions::new().ignore_crc32(true);
    let mut output = Vec::new();
    zip::read::read_zipfile_from_stream_with_options(&mut stream, options)
        .map_err(|err| Error::invalid_data(err.to_string()))?
        .ok_or_else(|| Error::invalid_data("missing DEFLATE data"))?
        .take(expected as u64 + 1)
        .read_to_end(&mut output)?;
    let mut sum = 1u32;
    let mut cumulative = 0u32;
    for byte in &output {
        sum = (sum + u32::from(*byte)) % 65521;
        cumulative = (cumulative + sum) % 65521;
    }
    if output.len() != expected || (cumulative << 16 | sum).to_be_bytes() != data[data.len() - 4..]
    {
        return Err(Error::invalid_data("PNG data checksum or length mismatch"));
    }
    Ok(output)
}
fn paeth(left: u8, up: u8, corner: u8) -> u8 {
    let prediction = i32::from(left) + i32::from(up) - i32::from(corner);
    [left, up, corner]
        .into_iter()
        .min_by_key(|value| (prediction - i32::from(*value)).abs())
        .unwrap()
}
pub fn read_png(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    let invalid = || Error::invalid_data("invalid PNG");
    let mut rest = bytes
        .strip_prefix(b"\x89PNG\r\n\x1a\n")
        .ok_or_else(invalid)?;
    let mut compressed = Vec::new();
    let mut palette = &[][..];
    let mut alpha = &[][..];
    let mut header = None;
    loop {
        let prefix = rest.get(..8).ok_or_else(invalid)?;
        let size = u32::from_be_bytes(prefix[..4].try_into().unwrap()) as usize;
        let end = size.checked_add(12).ok_or_else(invalid)?;
        let chunk = rest.get(..end).ok_or_else(invalid)?;
        let data = &chunk[8..end - 4];
        let mut crc = u32::MAX;
        for byte in &chunk[4..end - 4] {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb88320 & (crc & 1).wrapping_neg());
            }
        }
        if (!crc).to_be_bytes() != chunk[end - 4..] {
            return Err(invalid());
        }
        match &prefix[4..] {
            b"IHDR" if size == 13 && header.is_none() => header = Some(data),
            b"PLTE" => palette = data,
            b"tRNS" => alpha = data,
            b"IDAT" => compressed.extend_from_slice(data),
            b"IEND" => break,
            tag if tag[0].is_ascii_uppercase() => return Err(invalid()),
            _ => {}
        }
        rest = &rest[end..];
    }
    let header = header.ok_or_else(invalid)?;
    let width = u32::from_be_bytes(header[..4].try_into().unwrap());
    let height = u32::from_be_bytes(header[4..8].try_into().unwrap());
    if header[8] != 8 || header[10..] != [0, 0, 0] {
        return Err(Error::unsupported("expected non-interlaced 8-bit PNG"));
    }
    let color = header[9];
    let channels = match color {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => return Err(invalid()),
    };
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 || pixels > 1 << 27 {
        return Err(invalid());
    }
    let stride = width as usize * channels;
    let rows = inflate(&compressed, (stride + 1) * height as usize)?;
    let mut rgba = Vec::with_capacity(pixels as usize * 4);
    let mut previous = vec![0; stride];
    let mut current = vec![0; stride];
    for row in rows.chunks_exact(stride + 1) {
        for index in 0..stride {
            let left = index.checked_sub(channels).map_or(0, |pos| current[pos]);
            let corner = index.checked_sub(channels).map_or(0, |pos| previous[pos]);
            let up = previous[index];
            let value = match row[0] {
                0 => 0,
                1 => left,
                2 => up,
                3 => u8::midpoint(left, up),
                4 => paeth(left, up, corner),
                _ => return Err(invalid()),
            };
            current[index] = row[index + 1].wrapping_add(value);
        }
        for pixel in current.chunks_exact(channels) {
            let first = pixel[0];
            let value = match color {
                0 => [
                    first,
                    first,
                    first,
                    if alpha == [0, first] { 0 } else { 255 },
                ],
                2 => [
                    first,
                    pixel[1],
                    pixel[2],
                    if alpha == [0, first, 0, pixel[1], 0, pixel[2]] {
                        0
                    } else {
                        255
                    },
                ],
                3 => {
                    let start = first as usize * 3;
                    let rgb = palette.get(start..start + 3).ok_or_else(invalid)?;
                    [
                        rgb[0],
                        rgb[1],
                        rgb[2],
                        alpha.get(first as usize).copied().unwrap_or(255),
                    ]
                }
                4 => [first, first, first, pixel[1]],
                _ => [first, pixel[1], pixel[2], pixel[3]],
            };
            rgba.extend(value);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    Ok((width, height, rgba))
}
