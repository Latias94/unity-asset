#![cfg(feature = "audio")]
use indexmap::IndexMap;
use unity_asset_core::{UnityClass, UnityValue};
use unity_asset_decode::StreamingInfo;
use unity_asset_decode::audio::*;

fn stream(offset: Option<u64>, size: Option<u64>, path: &str) -> UnityValue {
    let mut value = IndexMap::new();
    if let Some(offset) = offset {
        value.insert("offset".into(), UnityValue::UInt(offset));
    }
    if let Some(size) = size {
        value.insert("size".into(), UnityValue::UInt(size));
    }
    value.insert("path".into(), UnityValue::String(path.into()));
    UnityValue::object(value)
}

fn clip_with_streams(resource: Option<UnityValue>, stream_data: Option<UnityValue>) -> AudioClip {
    let mut class = UnityClass::new(83, "AudioClip");
    if let Some(resource) = resource {
        class.set("m_Resource", resource);
    }
    if let Some(stream_data) = stream_data {
        class.set("m_StreamData", stream_data);
    }
    class.set("m_AudioData", UnityValue::Bytes(vec![1, 2, 3]));
    AudioClip::from_class(&class).unwrap()
}

#[test]
fn audio_stream_selection_uses_fallback_only_for_empty_resource() {
    let fallback = stream(Some(4), Some(3), "fallback.resS");
    let clip = clip_with_streams(Some(stream(Some(0), Some(0), "")), Some(fallback.clone()));
    assert_eq!(
        clip.resource,
        StreamingInfo::parse(Some(&fallback)).unwrap()
    );

    let primary = stream(Some(1), Some(2), "primary.resS");
    let clip = clip_with_streams(Some(primary.clone()), Some(fallback));
    assert_eq!(clip.resource, StreamingInfo::parse(Some(&primary)).unwrap());

    let clip = clip_with_streams(None, None);
    assert_eq!(&*clip.data(None).unwrap(), &[1, 2, 3]);
}

#[test]
fn invalid_named_audio_streams_report_size_and_range_errors() {
    let mut class = UnityClass::new(83, "AudioClip");
    class.set("m_Resource", stream(Some(0), None, "audio.resS"));
    assert!(AudioClip::from_class(&class).is_err());

    let mut class = UnityClass::new(83, "AudioClip");
    class.set("m_Resource", stream(Some(u64::MAX), Some(1), "audio.resS"));
    assert!(AudioClip::from_class(&class).is_err());
}

fn bank(version: u32, mode: u32, count: u32, headers: &[u8], names: &[u8], data: &[u8]) -> Vec<u8> {
    let mut out = b"FSB5".to_vec();
    for n in [
        version,
        count,
        headers.len() as u32,
        names.len() as u32,
        data.len() as u32,
        mode,
    ] {
        out.extend(n.to_le_bytes())
    }
    out.resize(if version == 1 { 60 } else { 64 }, 0);
    out.extend(headers);
    out.extend(names);
    out.extend(data);
    out
}
fn single(mode: u32, stereo: bool, frames: u64, data: &[u8]) -> Vec<u8> {
    let bits = (frames << 34) | (u64::from(stereo) << 5) | (8 << 1);
    bank(1, mode, 1, &bits.to_le_bytes(), &[], data)
}
#[test]
fn sniffer_requires_container_signatures() {
    use AudioContainer::*;
    for (data, expected) in [
        (b"FSB5".as_slice(), Fsb5),
        (b"OggS", Ogg),
        (b"RIFF1234WAVE", RiffWav),
        (b"RIFF1234WEBP", Unknown),
        (b"ID3", Id3),
        (&[0xff, 0xfb, 0x90, 0], Mp3),
        (b"1234ftypM4A ", Mp4),
        (b"", Unknown),
    ] {
        assert_eq!(sniff_audio_container(data), expected);
    }
}
#[test]
fn fsb_pcm16_round_trips_interleaved_stereo_wav() {
    let pcm = [-32768i16, 16384, 0, -16384, 8192, 32767]
        .into_iter()
        .flat_map(i16::to_le_bytes)
        .collect::<Vec<_>>();
    let audio = decode_audio(&single(2, true, 3, &pcm), 0).unwrap();
    assert_eq!((audio.channels, audio.sample_rate), (2, 44100));
    assert_eq!(audio.samples, [-1., 0.5, 0., -0.5, 0.25, 32767. / 32768.]);
    for format in [WavFormat::Pcm16, WavFormat::Float32] {
        let bytes = audio.to_wav(format).unwrap();
        assert_eq!(sniff_audio_container(&bytes), AudioContainer::RiffWav);
        assert_eq!(
            u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize,
            bytes.len() - 8
        );
        if format == WavFormat::Pcm16 {
            assert_eq!(&bytes[44..], pcm)
        }
        assert_eq!(decode_audio(&bytes, 0).unwrap(), audio);
    }
}
#[test]
fn pcm_depths_and_truncated_data() {
    for (mode, b) in [
        (1, vec![0, 192]),
        (3, vec![0, 0, 128, 0, 0, 64]),
        (4, vec![0, 0, 0, 128, 0, 0, 0, 64]),
        (5, vec![0, 0, 128, 191, 0, 0, 0, 63]),
    ] {
        assert_eq!(
            decode_audio(&single(mode, false, 2, &b), 0)
                .unwrap()
                .samples,
            [-1., 0.5]
        );
        assert!(decode_audio(&single(mode, false, 3, &b), 0).is_err());
    }
}
#[test]
fn surround_flags_do_not_shift_the_payload() {
    for (flag, channels) in [(2u64, 6u16), (3, 8)] {
        let bits = (1 << 34) | (flag << 5) | (8 << 1);
        let data = vec![42; usize::from(channels) * 2];
        let bytes = bank(1, 2, 1, &bits.to_le_bytes(), &[], &data);
        let sound = extract_fsb5(&bytes, 0).unwrap();
        assert_eq!((sound.channels, sound.data_offset), (channels, 0));
        assert_eq!(sound.payload, data);
    }
}
#[test]
fn version_zero_subsounds_names_offsets_and_extra_chunks() {
    let mut headers = ((2u64 << 34) | 17).to_le_bytes().to_vec();
    for (kind, body, more) in [
        (1u32, vec![2], true),
        (2, 32000u32.to_le_bytes().to_vec(), true),
        (3, vec![0, 0, 0, 0, 1, 0, 0, 0], false),
    ] {
        headers.extend(((kind << 25) | ((body.len() as u32) << 1) | u32::from(more)).to_le_bytes());
        headers.extend(body);
    }
    headers.extend(((1u64 << 34) | (1 << 7) | 18).to_le_bytes());
    let mut data = vec![0; 32];
    data.extend([0, 64]);
    let bytes = bank(0, 2, 2, &headers, b"\x08\0\0\0\x0a\0\0\0A\0B\0", &data);
    let parsed = inspect_fsb5(&bytes).unwrap();
    let a = &parsed.subsounds[0];
    assert_eq!(a.name.as_deref(), Some("A"));
    assert_eq!(
        (a.channels, a.frequency, a.loop_points),
        (2, 32000, Some((0, 1)))
    );
    assert_eq!(a.payload.len(), 32);
    assert_eq!(a.decode().unwrap().samples.len(), 4);
    let b = extract_fsb5(&bytes, 1).unwrap();
    assert_eq!(b.name.as_deref(), Some("B"));
    assert_eq!(b.frequency, 48000);
    assert_eq!(b.payload, [0, 64]);
    assert_eq!(b.decode().unwrap().samples, [0.5]);
    assert!(extract_fsb5(&bytes, 2).is_err());
    for n in 0..bytes.len() {
        assert!(inspect_fsb5(&bytes[..n]).is_err())
    }
}
#[test]
fn ima_predictors_interleave_and_reset_at_block_boundaries() {
    let mut data = vec![0u8; 144];
    data[0] = 10;
    data[4] = 20;
    data[8] = 0x21;
    data[12] = 0xa9;
    data[72] = 30;
    data[76] = 40;
    let audio = decode_audio(&single(7, true, 65, &data), 0).unwrap();
    let pcm: Vec<_> = audio.samples.iter().map(|v| (v * 32768.) as i16).collect();
    assert_eq!(&pcm[..6], &[10, 20, 11, 19, 14, 16]);
    assert_eq!(&pcm[128..], &[30, 40]);
    assert!(decode_audio(&single(7, true, 65, &data[..143]), 0).is_err());
}
#[test]
fn mpeg_layer_three_frames_in_bank() {
    // MPEG-1 Layer III, 128 kbps, 44100 Hz, zero granule lengths (silence).
    let mut frame = vec![0; 417];
    frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0]);
    let bytes = single(11, true, 3456, &frame.repeat(3));
    let audio = decode_audio(&bytes, 0).unwrap();
    assert_eq!(
        (audio.sample_rate, audio.channels, audio.samples.len()),
        (44100, 2, 6912)
    );
    assert!(audio.samples.iter().all(|&s| s == 0.));
    assert!(decode_audio(&single(11, true, 3456, &[0; 16]), 0).is_err());
}

#[test]
fn iso_media_brand_does_not_imply_aac() {
    for data in [
        b"\0\0\0\x14ftypM4A \0\0\0\0alac",
        b"\0\0\0\x14ftypisom\0\0\0\0avc1",
    ] {
        assert_eq!(sniff_audio_container(data), AudioContainer::Mp4);
        assert!(decode_audio(data, 0).is_err());
    }
}

#[test]
fn silent_layer_three_frames_with_and_without_id3() {
    // MPEG-1 Layer III, 128 kbps, 44.1 kHz, no padding, zero granule lengths.
    let mut frame = vec![0; 417];
    frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0]);
    for mut data in [
        Vec::new(),
        b"ID3\x04\0\0\0\0\0\x0cTIT2\0\0\0\x02\0\0\x03X".to_vec(),
    ] {
        data.extend(frame.repeat(4));
        let audio = decode_audio(&data, 0).unwrap();
        assert_eq!((audio.channels, audio.sample_rate), (2, 44100));
        assert!(!audio.samples.is_empty());
        assert!(audio.samples.iter().all(|&s| s == 0.));
    }
}

#[test]
fn unknown_vorbis_crc_and_truncation_are_errors() {
    let mut headers = ((256u64 << 34) | 17).to_le_bytes().to_vec();
    headers.extend(((11u32 << 25) | 8).to_le_bytes());
    headers.extend(0u32.to_le_bytes());
    let unknown = bank(1, 15, 1, &headers, &[], &[4, 0, 0]);
    assert!(matches!(
        extract_fsb5_vorbis_ogg(&unknown, 0),
        Err(unity_asset_decode::UnityAssetError::Unsupported(_))
    ));
    headers[12..16].copy_from_slice(&0xd6e0bbd4u32.to_le_bytes());
    let truncated = bank(1, 15, 1, &headers, &[], &[4, 0, 0]);
    assert!(extract_fsb5_vorbis_ogg(&truncated, 0).is_err());
}
