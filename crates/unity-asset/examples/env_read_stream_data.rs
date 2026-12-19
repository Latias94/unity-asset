use unity_asset::{Environment, ObjectView, Result, UnityAssetError, UnityValue};
fn main() -> Result<()> {
    let input = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "tests/samples/banner_1".into());
    let env = Environment::load(input)?;
    let view = env.snapshot();
    for id in view.objects()? {
        let c = view.get_object(id)?;
        let Some(path) = c
            .get_path("m_StreamData.path")
            .and_then(UnityValue::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let number = |key: &str| {
            c.get_path(key)
                .and_then(UnityValue::as_u64)
                .ok_or_else(|| UnityAssetError::not_found(key))
        };
        let data = view.read_stream_data(
            id,
            path,
            number("m_StreamData.offset")?,
            number("m_StreamData.size")?,
        )?;
        println!("{} {} bytes from {path}", env.locator(id)?, data.len());
    }
    Ok(())
}
