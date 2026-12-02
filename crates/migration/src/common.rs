use sea_orm_migration::{prelude::*, sea_orm::DbBackend};

/// A UTC timestamp column with at least millisecond precision on every
/// backend.
///
/// sea-query maps `timestamp_with_time_zone` to `TIMESTAMPTZ` on PostgreSQL
/// (microseconds) and to text on SQLite, but to a plain `TIMESTAMP` on MySQL,
/// which only stores whole seconds and overflows in 2038. MySQL gets
/// `DATETIME(6)` instead. Values are always written in UTC by the app.
pub fn timestamp(manager: &SchemaManager, col: impl IntoIden, nullable: bool) -> ColumnDef {
    let mut def = ColumnDef::new(col);
    match manager.get_database_backend() {
        DbBackend::MySql => def.custom("DATETIME(6)"),
        _ => def.timestamp_with_time_zone(),
    };
    if nullable {
        def.null();
    } else {
        def.not_null();
    }
    def
}
