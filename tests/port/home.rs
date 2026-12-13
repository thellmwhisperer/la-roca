use crate::{db::Paths, port_lab::Lab};
pub fn paths(d: &Lab) -> Paths {
    let data = d.join(".roca");
    let plugins = data.join("plugins");
    Paths {
        home: d.to_path_buf(),
        db: data.join("roca.db"),
        config: data.join("config.toml"),
        ops: plugins.join("roca-ops/roca-ops.db"),
        corpus: plugins.join("roca-corpus/roca-corpus.db"),
        cron: plugins.join("roca-cron/roca-cron.db"),
        plugins,
        data,
    }
}
