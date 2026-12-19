use unity_asset_decode::{DirResourceResolver, ResourceResolver, StreamingInfo};
#[test]
fn inline_ignores_empty_stream_references() {
    let mut stream = StreamingInfo {
        path: String::new(),
        offset: 1,
        size: 20,
    };
    assert_eq!(&*stream.data(b"inline", None).unwrap(), b"inline");
    stream.path = "unused.resS".into();
    stream.size = 0;
    assert_eq!(&*stream.data(b"inline", None).unwrap(), b"inline");
    stream.size = 2;
    assert!(stream.data(b"inline", None).is_err());
}
#[test]
fn directory_ranges_and_path_confinement() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("media");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(root.path().join("other"), b"secret").unwrap();
    std::fs::write(dir.join("sounds.resource"), b"abcdef").unwrap();
    let resolver = DirResourceResolver::new(dir);
    let mut info = StreamingInfo {
        offset: 2,
        size: 3,
        path: "archive:/cab/sounds.resource".into(),
    };
    assert_eq!(resolver.resolve(&info).unwrap(), b"cde");
    info.offset = u64::MAX;
    assert!(resolver.resolve(&info).is_err());
    info.offset = 4;
    assert!(resolver.resolve(&info).is_err());
    info.path = "../other".into();
    info.offset = 0;
    assert!(resolver.resolve(&info).is_err());
}
