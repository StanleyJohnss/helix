use crate::*;
pub fn open(_: &[u8]) -> Result<Opened> {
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
pub fn create(_: &Value, _: &dyn Fn(&str) -> Result<Vec<u8>>) -> Result<Vec<u8>> {
    bail!("Not built yet")
}
