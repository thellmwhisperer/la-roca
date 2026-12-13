// The published export fixtures number their synthetic objects within
// a prefix. Derive expected keys independently from those coordinates.
pub fn export_id(prefix: u32, n: u64) -> String {
    format!("{prefix:08x}-0000-4000-8000-{n:012}")
}
