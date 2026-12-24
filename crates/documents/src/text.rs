use crate::*;
pub fn decode(bytes: &[u8]) -> Option<String> {
    (!bytes.contains(&0))
        .then(|| String::from_utf8(bytes.to_vec()).ok())
        .flatten()
}
pub fn open(_: &Path, _: &[u8]) -> Result<Opened> {
    bail!("Not built yet")
}
pub fn read(_: &[u8], _: Option<&Location>, _: usize) -> Result<Excerpt> {
    bail!("Not built yet")
}
pub fn search(_: &[u8], _: &str, _: usize) -> Result<Vec<Match>> {
    bail!("Not built yet")
}
pub fn edit(_: &[u8], _: &[Change]) -> Result<Vec<u8>> {
    bail!("Not built yet")
}
pub fn compare(_: &[u8], _: &[u8]) -> Result<Vec<Difference>> {
    bail!("Not built yet")
}
pub fn create(_: &Value) -> Result<Vec<u8>> {
    bail!("Not built yet")
}
