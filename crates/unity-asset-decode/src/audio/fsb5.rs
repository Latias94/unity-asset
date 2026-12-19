//! FSB5 sample descriptors borrow their encoded data, including alignment
//! padding up to the next subsound. PCM decode observes the exact frame count.
use super::{DecodedAudio, Error, Result, decode_stream, ima};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fsb5Codec {
    Pcm8,
    Pcm16,
    Pcm24,
    Pcm32,
    PcmFloat,
    GcAdpcm,
    ImaAdpcm,
    Vag,
    HeVag,
    Xma,
    Mpeg,
    Celt,
    At9,
    Xwma,
    Vorbis,
    Fadpcm,
    Opus,
    Unknown(u32),
}
impl From<u32> for Fsb5Codec {
    fn from(n: u32) -> Self {
        use Fsb5Codec::*;
        match n {
            1 => Pcm8,
            2 => Pcm16,
            3 => Pcm24,
            4 => Pcm32,
            5 => PcmFloat,
            6 => GcAdpcm,
            7 => ImaAdpcm,
            8 => Vag,
            9 => HeVag,
            10 => Xma,
            11 => Mpeg,
            12 => Celt,
            13 => At9,
            14 => Xwma,
            15 => Vorbis,
            16 => Fadpcm,
            17 => Opus,
            _ => Unknown(n),
        }
    }
}
#[derive(Debug, Clone)]
pub struct Fsb5Header {
    pub magic: [u8; 4],
    pub version: u32,
    pub num_samples: u32,
    pub sample_header_size: u32,
    pub name_table_size: u32,
    pub data_size: u32,
    pub mode: Fsb5Codec,
    pub zero: [u8; 8],
    pub hash: [u8; 16],
    pub guid: [u8; 8],
}
#[derive(Debug, Clone)]
pub struct Fsb5Subsound<'a> {
    pub name: Option<String>,
    pub codec: Fsb5Codec,
    pub frequency_index: u8,
    pub frequency: u32,
    pub channels: u16,
    pub data_offset: u32,
    pub samples: u32,
    pub loop_points: Option<(u32, u32)>,
    pub vorbis_crc: Option<u32>,
    pub chunks: Vec<(u8, &'a [u8])>,
    pub payload: &'a [u8],
}
#[derive(Debug, Clone)]
pub struct Fsb5<'a> {
    pub header: Fsb5Header,
    pub subsounds: Vec<Fsb5Subsound<'a>>,
}

fn take<'a>(data: &mut &'a [u8], size: usize) -> Result<&'a [u8]> {
    let (head, tail) = data
        .split_at_checked(size)
        .ok_or_else(|| Error::invalid_data("truncated FSB5 section"))?;
    *data = tail;
    Ok(head)
}
fn array<const N: usize>(data: &mut &[u8]) -> Result<[u8; N]> {
    Ok(take(data, N)?.try_into().unwrap())
}
fn word(data: &mut &[u8]) -> Result<u32> {
    Ok(u32::from_le_bytes(array(data)?))
}

pub fn inspect_fsb5(mut data: &[u8]) -> Result<Fsb5<'_>> {
    let magic = array(&mut data)?;
    if &magic != b"FSB5" {
        return Err(Error::format("expected FSB5"));
    }
    let version = word(&mut data)?;
    if version > 1 {
        return Err(Error::unsupported(format!("FSB5 version {version}")));
    }
    let num_samples = word(&mut data)?;
    let sample_header_size = word(&mut data)?;
    let name_table_size = word(&mut data)?;
    let data_size = word(&mut data)?;
    let mode = word(&mut data)?.into();
    if version == 0 {
        take(&mut data, 4)?;
    }
    let header = Fsb5Header {
        magic,
        version,
        num_samples,
        sample_header_size,
        name_table_size,
        data_size,
        mode,
        zero: array(&mut data)?,
        hash: array(&mut data)?,
        guid: array(&mut data)?,
    };
    let mut descriptors = take(&mut data, sample_header_size as usize)?;
    let names = take(&mut data, name_table_size as usize)?;
    let payload = take(&mut data, data_size as usize)?;
    if num_samples > sample_header_size / 8
        || (!names.is_empty() && num_samples > name_table_size / 4)
    {
        return Err(Error::invalid_data("invalid FSB5 sample count"));
    }
    let mut subsounds = Vec::new();
    let mut offsets = names;
    for _ in 0..num_samples {
        let bits = u64::from_le_bytes(array(&mut descriptors)?);
        let mut more = bits & 1 != 0;
        let frequency_index = ((bits >> 1) & 15) as u8;
        let mut frequency = [
            4000, 8000, 11000, 11025, 16000, 22050, 24000, 32000, 44100, 48000, 96000,
        ]
        .get(frequency_index as usize)
        .copied()
        .unwrap_or(0);
        let mut channels = 1 + ((bits >> 5) & 1) as u16;
        let data_offset = (((bits >> 6) & 0x0fff_ffff) * 16) as u32;
        let samples = (bits >> 34) as u32;
        let mut chunks = Vec::new();
        let mut loop_points = None;
        let mut vorbis_crc = None;
        while more {
            let chunk = word(&mut descriptors)?;
            more = chunk & 1 != 0;
            let kind = (chunk >> 25) as u8;
            let mut body = take(&mut descriptors, ((chunk >> 1) & 0xff_ffff) as usize)?;
            chunks.push((kind, body));
            match kind {
                1 => channels = take(&mut body, 1)?[0] as u16,
                2 => frequency = word(&mut body)?,
                3 => loop_points = Some((word(&mut body)?, word(&mut body)?)),
                11 => vorbis_crc = Some(word(&mut body)?),
                _ => {}
            }
        }
        let name = if names.is_empty() {
            None
        } else {
            let offset = word(&mut offsets)?;
            if offset < num_samples * 4 {
                return Err(Error::invalid_data("FSB5 name inside offset table"));
            }
            let tail = names
                .get(offset as usize..)
                .ok_or_else(|| Error::invalid_data("invalid FSB5 name offset"))?;
            let end = tail
                .iter()
                .position(|&b| b == 0)
                .ok_or_else(|| Error::invalid_data("unterminated FSB5 name"))?;
            Some(String::from_utf8_lossy(&tail[..end]).into_owned())
        };
        subsounds.push(Fsb5Subsound {
            name,
            codec: mode,
            frequency_index,
            frequency,
            channels,
            data_offset,
            samples,
            loop_points,
            vorbis_crc,
            chunks,
            payload: &[],
        });
    }
    let mut end = payload.len();
    for s in subsounds.iter_mut().rev() {
        let start = s.data_offset as usize;
        s.payload = payload
            .get(start..end)
            .ok_or_else(|| Error::invalid_data("invalid FSB5 sample offsets"))?;
        end = start;
    }
    Ok(Fsb5 { header, subsounds })
}
pub fn extract_fsb5(data: &[u8], index: usize) -> Result<Fsb5Subsound<'_>> {
    inspect_fsb5(data)?
        .subsounds
        .into_iter()
        .nth(index)
        .ok_or_else(|| Error::not_found(format!("FSB5 subsound {index}")))
}
impl Fsb5Subsound<'_> {
    pub fn decode(&self) -> Result<DecodedAudio> {
        use Fsb5Codec::*;
        let width = match self.codec {
            Pcm8 => 1,
            Pcm16 => 2,
            Pcm24 => 3,
            Pcm32 | PcmFloat => 4,
            ImaAdpcm | Mpeg => 0,
            Vorbis => {
                return Err(Error::unsupported(
                    "FSB5 Vorbis decoding requires FMOD Vorbis setup reconstruction",
                ));
            }
            other => return Err(Error::unsupported(format!("FSB5 {other:?}"))),
        };
        if self.frequency == 0 || self.channels == 0 || self.samples == 0 {
            return Err(Error::invalid_data("invalid FSB5 audio parameters"));
        }
        let count = (self.samples as usize)
            .checked_mul(self.channels as usize)
            .ok_or_else(|| Error::invalid_data("FSB5 sample count overflow"))?;
        let samples = match self.codec {
            Mpeg => {
                let mut audio = decode_stream(self.payload)?;
                if audio.channels != self.channels
                    || audio.sample_rate != self.frequency
                    || audio.samples.len() < count
                {
                    return Err(Error::invalid_data(
                        "FSB5 MPEG stream does not match header",
                    ));
                }
                audio.samples.truncate(count);
                audio.samples
            }
            ImaAdpcm => ima::decode(self.payload, self.channels as usize, count)?,
            _ => {
                if count > self.payload.len() / width {
                    return Err(Error::invalid_data("truncated FSB5 PCM"));
                }
                self.payload
                    .chunks_exact(width)
                    .take(count)
                    .map(|b| match self.codec {
                        Pcm8 => (b[0] as f32 - 128.) / 128.,
                        Pcm16 => i16::from_le_bytes(b.try_into().unwrap()) as f32 / 32768.,
                        Pcm24 => i32::from_le_bytes([0, b[0], b[1], b[2]]) as f32 / 2147483648.,
                        Pcm32 => i32::from_le_bytes(b.try_into().unwrap()) as f32 / 2147483648.,
                        PcmFloat => f32::from_le_bytes(b.try_into().unwrap()),
                        _ => unreachable!(),
                    })
                    .collect()
            }
        };
        Ok(DecodedAudio {
            sample_rate: self.frequency,
            channels: self.channels,
            samples,
        })
    }
}
