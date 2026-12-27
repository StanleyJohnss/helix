use super::*;
#[test]
fn an_impossible_git_blob_length_is_a_read_error() -> Result<()> {
    // A truncated cat-file response can declare more bytes than a Vec can hold.
    let mut child = Command::new("/bin/sh")
        .args(["-c", r#"read -r oid && echo "$oid blob $1""#, "cat-file"])
        .arg(usize::MAX.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let out = BufReader::new(child.stdout.take().unwrap());
    let mut reader = Reader { child, out };
    assert!(reader.blob("a1").is_err());
    Ok(())
}
