pub fn insert(db: &rusqlite::Connection, id: i64, content: &str) {
    db.execute("INSERT INTO memory_records(canonical_digest,provenance,layer,content,origin) VALUES('seed','core','project',?,'agent')",[content]).unwrap();
    db.execute("INSERT INTO migration_batches(migration,batch_id,destination_table,source_database,source_table,row_count,canonical_digest,high_water_mark) VALUES('data2-memory-custody','fixture','memory_records','core','memories',1,'seed',?)",[id]).unwrap();
    db.execute("INSERT INTO custody_memberships(migration,source_database,source_table,source_key,destination_table,destination_key,canonical_digest,batch_id) VALUES('data2-memory-custody','core','memories',?,'memory_records','1','seed','fixture')",[id]).unwrap();
}
