use rusqlite::{Connection, functions::FunctionFlags, types::ValueRef};
use sha2::{Digest, Sha256};
pub fn sqlite_functions(db: &Connection) -> rusqlite::Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8
        | FunctionFlags::SQLITE_DETERMINISTIC
        | FunctionFlags::SQLITE_INNOCUOUS;
    db.create_scalar_function("roca_payload_hash", -1, flags, |ctx| {
        let mut hash = Sha256::new();
        for i in 0..ctx.len() {
            let num;
            let (tag, bytes): (u8, &[u8]) = match ctx.get_raw(i) {
                ValueRef::Null => (0, &[]),
                ValueRef::Integer(n) => {
                    num = n.to_be_bytes();
                    (1, &num)
                }
                ValueRef::Real(n) => {
                    num = if n == 0.0 { 0.0f64 } else { n }.to_be_bytes();
                    (2, &num)
                }
                ValueRef::Text(s) => (4, s),
                ValueRef::Blob(s) => (5, s),
            };
            hash.update([tag]);
            hash.update((bytes.len() as u64).to_be_bytes());
            hash.update(bytes);
        }
        Ok(format!("{:x}", hash.finalize()))
    })
}
