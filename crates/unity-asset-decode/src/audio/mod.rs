//! Container-aware audio extraction. FMOD banks retain their native payloads.
mod fsb5;
mod fsb5_vorbis;
mod ima;
use crate::{ResourceResolver, Result, StreamingInfo, UnityAssetError as Error, bytes, uint};
pub use fsb5::{Fsb5, Fsb5Codec, Fsb5Header, Fsb5Subsound, extract_fsb5, inspect_fsb5};
pub use fsb5_vorbis::extract_fsb5_vorbis_ogg;
use std::{
    borrow::Cow,
    io::{Cursor, ErrorKind},
};
use symphonia::core::{
    audio::SampleBuffer, errors::Error as SymphoniaError, io::MediaSourceStream, probe::Hint,
};
use unity_asset_core::UnityClass;

/// An individual sample in a multi-subsound bank.
pub type Fsb5Sample<'a> = Fsb5Subsound<'a>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioContainer {
    Fsb5,
    Ogg,
    RiffWav,
    Mp3,
    /// ISO base media container. The track codec is determined by the demuxer.
    Mp4,
    /// ID3 metadata alone does not identify the following audio format.
    Id3,
    Unknown,
}
pub fn sniff_audio_container(data: &[u8]) -> AudioContainer {
    use AudioContainer::*;
    if data.starts_with(b"FSB5") {
        Fsb5
    } else if data.starts_with(b"OggS") {
        Ogg
    } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WAVE") {
        RiffWav
    } else if data.get(4..8) == Some(b"ftyp") {
        Mp4
    } else if data.starts_with(b"ID3") {
        Id3
    } else if matches!(data,[0xff,b,c,_,..] if b&0xe0==0xe0 && b&6==2 && b&0x18!=8 && c&0xf0!=0xf0 && c&0x0c!=0x0c)
    {
        Mp3
    } else {
        Unknown
    }
}
#[derive(Debug, Clone)]
pub struct AudioClip {
    pub name: String,
    pub channels: u32,
    pub frequency: u32,
    pub bits_per_sample: u32,
    pub subsound_index: u32,
    pub resource: StreamingInfo,
    pub audio_data: Vec<u8>,
}
impl AudioClip {
    pub fn from_class(c: &UnityClass) -> Result<Self> {
        let field = |k| c.get(k).map_or(Ok(0), |v| uint(Some(v), k));
        Ok(Self {
            name: c.name().unwrap_or_default().into(),
            channels: field("m_Channels")?,
            frequency: field("m_Frequency")?,
            bits_per_sample: field("m_BitsPerSample")?,
            subsound_index: field("m_SubsoundIndex")?,
            resource: StreamingInfo::parse(c.get("m_Resource").or_else(|| c.get("m_StreamData")))?,
            audio_data: bytes(c.get("m_AudioData").or_else(|| c.get("m_Data")))?,
        })
    }
    pub fn data(&self, resolver: Option<&dyn ResourceResolver>) -> Result<Cow<'_, [u8]>> {
        self.resource.data(&self.audio_data, resolver)
    }
    pub fn decode(&self, resolver: Option<&dyn ResourceResolver>) -> Result<DecodedAudio> {
        decode_audio(&self.data(resolver)?, self.subsound_index as usize)
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedAudio {
    pub sample_rate: u32,
    pub channels: u16,
    /// Frame-major, interleaved samples in native channel order.
    pub samples: Vec<f32>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WavFormat {
    Pcm16,
    Float32,
}
impl DecodedAudio {
    pub fn to_wav(&self, format: WavFormat) -> Result<Vec<u8>> {
        if self.channels == 0
            || self.sample_rate == 0
            || self.samples.is_empty()
            || !self.samples.len().is_multiple_of(self.channels as usize)
        {
            return Err(Error::invalid_data("invalid audio frames"));
        }
        let (tag, width) = match format {
            WavFormat::Pcm16 => (1u16, 2u16),
            WavFormat::Float32 => (3, 4),
        };
        let overflow = || Error::invalid_data("WAV field overflow");
        let alignment = self.channels.checked_mul(width).ok_or_else(overflow)?;
        let rate = self
            .sample_rate
            .checked_mul(alignment as u32)
            .ok_or_else(overflow)?;
        let len = u32::try_from(self.samples.len())
            .ok()
            .and_then(|n| n.checked_mul(width as u32))
            .filter(|&n| n <= u32::MAX - 44)
            .ok_or_else(overflow)?;
        let mut wav = Vec::with_capacity(len as usize + 44);
        wav.extend(b"RIFF");
        wav.extend((len + 36).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(tag.to_le_bytes());
        wav.extend(self.channels.to_le_bytes());
        wav.extend(self.sample_rate.to_le_bytes());
        wav.extend(rate.to_le_bytes());
        wav.extend(alignment.to_le_bytes());
        wav.extend((width * 8).to_le_bytes());
        wav.extend(b"data");
        wav.extend(len.to_le_bytes());
        for &s in &self.samples {
            match format {
                WavFormat::Pcm16 => wav.extend(((s * 32768.).round() as i16).to_le_bytes()),
                WavFormat::Float32 => wav.extend(s.to_le_bytes()),
            }
        }
        Ok(wav)
    }
}
pub fn decode_audio(data: &[u8], subsound: usize) -> Result<DecodedAudio> {
    match sniff_audio_container(data) {
        AudioContainer::Fsb5 => extract_fsb5(data, subsound)?.decode(),
        AudioContainer::Unknown => Err(Error::unsupported("unknown audio container")),
        _ if subsound != 0 => Err(Error::invalid_data("non-bank subsound index")),
        _ => decode_stream(data),
    }
}
fn decode_stream(data: &[u8]) -> Result<DecodedAudio> {
    let stream = MediaSourceStream::new(Box::new(Cursor::new(data.to_vec())), Default::default());
    let err = |e| Error::with_source("decoding audio stream", e);
    let mut format = symphonia::default::get_probe()
        .format(
            &Hint::new(),
            stream,
            &Default::default(),
            &Default::default(),
        )
        .map_err(err)?
        .format;
    let codecs = symphonia::default::get_codecs();
    let (id, mut decoder) = format
        .tracks()
        .iter()
        .find_map(|track| {
            codecs
                .make(&track.codec_params, &Default::default())
                .ok()
                .map(|decoder| (track.id, decoder))
        })
        .ok_or_else(|| Error::unsupported("no decodable audio track"))?;
    let mut spec = None;
    let mut samples = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(SymphoniaError::IoError(e)) if e.kind() == ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(err(e)),
        };
        if packet.track_id() != id {
            continue;
        }
        let decoded = decoder.decode(&packet).map_err(err)?;
        if *spec.get_or_insert(*decoded.spec()) != *decoded.spec() {
            return Err(Error::unsupported("changing audio format"));
        }
        let mut buffer = SampleBuffer::<f32>::new(decoded.capacity() as u64, *decoded.spec());
        buffer.copy_interleaved_ref(decoded);
        samples.extend_from_slice(buffer.samples());
    }
    let spec = spec
        .filter(|_| !samples.is_empty())
        .ok_or_else(|| Error::invalid_data("no decoded audio frames"))?;
    Ok(DecodedAudio {
        sample_rate: spec.rate,
        channels: spec.channels.count() as u16,
        samples,
    })
}
