use crate::*;
pub fn open(_: &Path, _: &[u8]) -> Result<Opened> {
    bail!("Not built yet")
}
pub fn read(_: &Path, _: &[u8], _: Option<&Location>, _: usize) -> Result<Excerpt> {
    bail!("Not built yet")
}
pub fn search(_: &Path, _: &[u8], _: &str, _: usize) -> Result<Vec<Match>> {
    bail!("Not built yet")
}
pub fn edit(_: &Path, _: &[u8], _: &[Change]) -> Result<Vec<u8>> {
    bail!("Not built yet")
}
pub fn compare(_: &Path, _: &[u8], _: &[u8]) -> Result<Vec<Difference>> {
    bail!("Not built yet")
}
pub fn create(_: &Path, _: &Value) -> Result<Vec<u8>> {
    bail!("Not built yet")
}
pub fn window(_: &Path, _: &[u8], _: &str, _: usize, _: usize) -> Result<Value> {
    bail!("Not built yet")
}
