// A transaction can cover several batches. Mark each batch inside that
// transaction so an interrupted import exposes neither rows nor receipts.
use super::*;

fn exists(db: &Connection, table: &str) -> Res<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?)",
        [table],
        |row| row.get(0),
    )
    .map_err(err)
}

pub(in crate::db) fn installed_version(db: &Connection) -> Res<Option<i64>> {
    if !exists(db, "plugin_schema")? {
        return Ok(None);
    }
    db.query_row(
        "SELECT schema_version FROM plugin_schema WHERE singleton=1",
        [],
        |row| row.get(0),
    )
    .optional()
    .map_err(err)
}

fn adopt(db: &Connection, tables: &str) -> Res<()> {
    let keys = |table| {
        db.query_row(
            "SELECT count(*) FROM pragma_table_info(?) WHERE pk>0",
            [table],
            |row| row.get::<_, i64>(0),
        )
        .map_err(err)
    };
    if keys("migration_batches")? == 2 && keys("custody_memberships")? == 4 {
        return Ok(());
    }
    // Older ledgers identified a batch globally. Keep their rows with an
    // empty owner so they cannot certify a new migration.
    let column = |table: &str, col: &'static str| -> Res<&'static str> {
        let present = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?) WHERE name=?)",
                (table, col),
                |row| row.get::<_, bool>(0),
            )
            .map_err(err)?;
        Ok(if present { col } else { "''" })
    };
    let batch_migration = column("migration_batches", "migration")?;
    let destination = column("migration_batches", "destination_table")?;
    let member_migration = column("custody_memberships", "migration")?;
    db.execute_batch(&format!(
        "
        CREATE TABLE migration_batches_adopted AS SELECT {batch_migration} AS migration,
          batch_id,{destination} AS destination_table,source_database,source_table,row_count,
          canonical_digest,high_water_mark,committed_at FROM migration_batches;
        CREATE TABLE custody_memberships_adopted AS SELECT {member_migration} AS migration,
          source_database,source_table,source_key,destination_table,destination_key,
          canonical_digest,batch_id FROM custody_memberships;
        DROP TABLE custody_memberships;
        DROP TABLE migration_batches;
        {tables}
        INSERT INTO migration_batches SELECT * FROM migration_batches_adopted;
        INSERT INTO custody_memberships SELECT * FROM custody_memberships_adopted;
        DROP TABLE migration_batches_adopted;
        DROP TABLE custody_memberships_adopted;
    "
    ))
    .map_err(|e| format!("adopt custody tables into named migrations: {e}"))
}

pub(in crate::db) fn prepare_schema(
    tx: &Connection,
    plugin: &str,
    schema: i64,
    index: i64,
) -> Res<()> {
    let sql = include_str!("../schema/ledger.sql");
    let (tables, indexes) = sql.split_at(sql.find("CREATE INDEX").expect("ledger indexes"));
    tx.execute_batch(tables).map_err(err)?;
    adopt(tx, tables)?;
    tx.execute_batch(indexes).map_err(err)?;
    let prev = tx
        .query_row(
            "SELECT plugin_name,schema_version,index_version FROM plugin_schema WHERE singleton=1",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()
        .map_err(err)?;
    if let Some((name, version, idx)) = prev {
        if name != plugin {
            return Err(format!(
                "plugin database belongs to {name:?}, not {plugin:?}"
            ));
        }
        if version > schema || idx > index {
            return Err(format!(
                "plugin database schema/index {version}/{idx} is newer than supported {schema}/{index}"
            ));
        }
        if (version, idx) != (schema, index) {
            tx.execute("UPDATE plugin_schema SET schema_version=?,index_version=?,prepared_at=datetime('now'),updated_at=datetime('now') WHERE singleton=1",
                (schema,index)).map_err(err)?;
            tx.execute(
                "UPDATE plugin_migrations SET migration_state='prepared',verification_digest=NULL,
              verified_at=NULL,updated_at=datetime('now') WHERE migration_state<>'prepared'",
                [],
            )
            .map_err(err)?;
        }
    } else {
        tx.execute("INSERT INTO plugin_schema(singleton,plugin_name,schema_version,index_version,migration_state) VALUES(1,?,?,?,'prepared')",
            (plugin,schema,index)).map_err(err)?;
    }
    Ok(())
}

fn declaration(db: &Connection, name: &str) -> Res<Option<(String, String)>> {
    if !exists(db, "plugin_schema")? {
        return Err("plugin migration ledger is absent".into());
    }
    db.query_row(
        "SELECT destination_table,migration_state FROM plugin_migrations WHERE migration=?",
        [name],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(err)
}

pub(super) fn prepare_ledger(db: &Connection, name: &str, dest: &str) -> Res<()> {
    match declaration(db,name)? {
        Some((destination,_)) if destination!=dest =>
            Err(format!("migration {name:?} owns destination {destination:?}, not {dest:?}")),
        Some(_)=>Ok(()),
        None=>db.execute("INSERT INTO plugin_migrations(migration,destination_table,migration_state) VALUES(?,?,'prepared')",
            (name,dest)).map(|_|()).map_err(err)
    }
}

pub(super) fn seal(db: &Connection, name: &str, digest: &str, empty: bool) -> Res<()> {
    let (target, population, message) = if empty {
        (
            "verified-empty",
            "NOT EXISTS (SELECT 1 FROM custody_memberships WHERE migration=?4)",
            "is not an empty population",
        )
    } else {
        (
            "verified",
            "EXISTS (SELECT 1 FROM migration_batches WHERE migration=?4)",
            "has no committed batch to verify",
        )
    };
    let changed = db
        .execute(
            &format!(
                "UPDATE plugin_migrations SET migration_state=?1,verification_digest=?2,
            verified_at=datetime('now'),updated_at=datetime('now')
            WHERE migration=?3 AND migration_state<>'verified' AND {population}"
            ),
            (target, digest, name, name),
        )
        .map_err(err)?;
    if changed != 1 {
        return Err(format!("migration {name:?} {message}"));
    }
    Ok(())
}

pub(super) type Receipt = (String, String, i64, String, String);

pub(super) fn receipt(db: &Connection, migration: &str, id: &str) -> Res<Option<Receipt>> {
    db.query_row(
        "SELECT source_database,source_table,row_count,canonical_digest,high_water_mark
                   FROM migration_batches WHERE migration=? AND batch_id=?",
        (migration, id),
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )
    .optional()
    .map_err(err)
}

pub(super) struct Batch<'a> {
    pub(super) migration: &'a str,
    pub(super) id: &'a str,
    pub(super) source: &'a str,
    pub(super) table: &'a str,
    pub(super) destination: &'a str,
}

impl Batch<'_> {
    /// Standalone batches temporarily require foreign key enforcement. Reuse
    /// the caller's transaction for grouped imports instead (see begin).
    pub(super) fn atomic(
        &self,
        db: &Connection,
        write: impl FnOnce(&Connection) -> Res<bool>,
    ) -> Res<()> {
        let prior = db
            .query_row("PRAGMA foreign_keys", [], |row| row.get::<_, bool>(0))
            .map_err(err)?;
        if !prior {
            db.execute_batch("PRAGMA foreign_keys=ON").map_err(err)?;
        }
        let result = (|| {
            let tx = db.unchecked_transaction().map_err(err)?;
            self.begin(&tx)?;
            if write(&tx)? {
                tx.commit().map_err(err)
            } else {
                tx.rollback().map_err(err)
            }
        })();
        if !prior {
            db.execute_batch("PRAGMA foreign_keys=OFF").map_err(err)?;
        }
        result
    }
    pub(super) fn begin(&self, db: &Connection) -> Res<()> {
        let Some((dest, state)) = declaration(db, self.migration)? else {
            return Err(format!("migration {:?} is not prepared", self.migration));
        };
        if state == "verified" {
            return Err("verified migration cannot accept another batch".into());
        }
        if !matches!(
            state.as_str(),
            "prepared" | "verified-empty" | "batch-in-progress"
        ) {
            return Err(format!(
                "migration {:?} state is {:?}, want \"prepared\", \"batch-in-progress\", or \"verified-empty\"",
                self.migration, state
            ));
        }
        if dest != self.destination {
            return Err(format!(
                "migration {:?} owns destination {dest:?} and cannot write into {:?}",
                self.migration, self.destination
            ));
        }
        let replay = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM migration_batches WHERE migration=? AND batch_id=?)",
                (self.migration, self.id),
                |r| r.get::<_, bool>(0),
            )
            .map_err(err)?;
        if replay {
            return Err(format!("migration batch is already committed: {}", self.id));
        }
        db.execute("UPDATE plugin_migrations SET migration_state='batch-in-progress',verification_digest=NULL,
                   verified_at=NULL,updated_at=datetime('now') WHERE migration=?",[self.migration]).map_err(err)?;
        Ok(())
    }
    pub(super) fn membership(
        &self,
        db: &Connection,
        key: &str,
        target: &str,
        digest: &str,
    ) -> Res<()> {
        self.membership_into(db, key, self.destination, target, digest)
    }
    pub(super) fn membership_into(
        &self,
        db: &Connection,
        key: &str,
        destination: &str,
        target: &str,
        digest: &str,
    ) -> Res<()> {
        if destination != self.destination {
            return Err(format!(
                "migration {:?} owns destination {:?} and cannot write into {destination:?}",
                self.migration, self.destination
            ));
        }
        db.execute("INSERT INTO custody_memberships(migration,source_database,source_table,source_key,destination_table,destination_key,canonical_digest,batch_id) VALUES(?,?,?,?,?,?,?,?)",
           params![self.migration,self.source,self.table,key,self.destination,target,digest,self.id]).map_err(err)?;
        Ok(())
    }
    pub(super) fn commit(&self, db: &Connection, n: usize, digest: &str, mark: &str) -> Res<()> {
        let count = db
            .query_row(
                "SELECT COUNT(*) FROM custody_memberships WHERE migration=? AND batch_id=?",
                (self.migration, self.id),
                |r| r.get::<_, i64>(0),
            )
            .map_err(err)?;
        if count != n as i64 {
            return Err(format!(
                "migration batch row count is {n}, but {count} memberships were recorded"
            ));
        }
        db.execute("INSERT INTO migration_batches(migration,batch_id,destination_table,source_database,source_table,row_count,canonical_digest,high_water_mark) VALUES(?,?,?,?,?,?,?,?)",
            params![self.migration,self.id,self.destination,self.source,self.table,n as i64,digest,mark]).map_err(err)?;
        Ok(())
    }
}
#[cfg(test)]
#[allow(non_snake_case)]
#[path = "../../../tests/ingesta/ledger.rs"]
mod tests;
