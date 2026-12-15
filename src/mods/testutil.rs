//! テスト用に小さな jar をメモリ上で組み立てるヘルパー。

use std::io::{Cursor, Write};

use zip::write::SimpleFileOptions;

/// (パス, 内容) の一覧から jar (zip) のバイト列を作る。
pub fn build_jar(files: &[(&str, &str)]) -> Vec<u8> {
    let bytes: Vec<(&str, &[u8])> = files.iter().map(|(n, c)| (*n, c.as_bytes())).collect();
    build_jar_bytes(&bytes)
}

/// バイト列を含められる版 (内包 jar 用)。
pub fn build_jar_bytes(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, content) in files {
        w.start_file(*name, opts).expect("start_file");
        w.write_all(content).expect("write");
    }
    w.finish().expect("finish").into_inner()
}

/// Fabric 風の jar を作る。
pub fn fabric_jar(id: &str, name: &str, version: &str) -> Vec<u8> {
    let json =
        format!(r#"{{"schemaVersion":1,"id":"{id}","name":"{name}","version":"{version}"}}"#);
    build_jar(&[("fabric.mod.json", &json)])
}
