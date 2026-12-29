//! Saved connections. Managers and support services have a table each.
use super::*;
use thelxinoe_database::Database;

impl Kind {
    pub(in crate::managers) fn table(self) -> &'static str {
        if self.is_manager() {
            "manager_services"
        } else {
            "support_services"
        }
    }
}
impl rusqlite::types::FromSql for Kind {
    fn column_result(value: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        Kind::of(value.as_str()?).ok_or(rusqlite::types::FromSqlError::InvalidType)
    }
}
impl rusqlite::ToSql for Kind {
    fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
        Ok(self.as_str().into())
    }
}

pub(in crate::managers) async fn load(
    db: &Database,
    id: String,
) -> anyhow::Result<Option<Service>> {
    db.read("managers.media_service.load", move |db| {
        const COLUMNS: &str = "id,name,kind,container_id,container_name,port,url_base,access_revision,generation,credential,media_source,operational";
        Ok(db
            .query_row(
                &format!("SELECT {COLUMNS},defaults FROM manager_services WHERE id=?1 AND enabled=1 UNION ALL SELECT {COLUMNS},'null' FROM support_services WHERE id=?1"),
                [id],
                |r| {
                    Ok(Service {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        kind: r.get(2)?,
                        container: r.get(3)?,
                        container_name: r.get(4)?,
                        port: r.get(5)?,
                        url_base: r.get(6)?,
                        access_revision: r.get(7)?,
                        generation: r.get(8)?,
                        credential: r.get(9)?,
                        media_source: r.get(10)?,
                        scope: if r.get(11)? {
                            ownership::Scope::Operational
                        } else {
                            ownership::Scope::Validation
                        },
                        defaults: serde_json::from_str(&r.get::<_, String>(12)?)
                            .unwrap_or(Value::Null),
                    })
                },
            )
            .optional()?)
    })
    .await
}

pub(super) async fn operational_manager(
    db: &Database,
    kind: String,
) -> anyhow::Result<Option<String>> {
    db.read("managers.media_service.operational_manager", move |db| {
        Ok(db
            .query_row(
                "SELECT id FROM manager_services WHERE operational=1 AND kind=?1",
                [kind],
                |r| r.get(0),
            )
            .optional()?)
    })
    .await
}

/// The id kept for `kind`, including by a manager that was forgotten or retired.
pub(in crate::managers) async fn registered(
    db: &Database,
    kind: Kind,
) -> anyhow::Result<Option<String>> {
    db.read("managers.media_service.registered", move |db| {
        Ok(db
            .query_row(
                &format!("SELECT id FROM {} WHERE kind=?1", kind.table()),
                [kind],
                |r| r.get(0),
            )
            .optional()?)
    })
    .await
}

/// Save a Connected service, or an installation's own container under its setup hold.
pub(in crate::managers) async fn register(
    db: &Database,
    id: String,
    input: Registration,
    endpoint: Endpoint,
    credential: Vec<u8>,
    actor: String,
) -> anyhow::Result<bool> {
    db.write("managers.media_service.register", move |db| {
        let table = input.kind.table();
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let allowed: bool = match &input.setup {
            Some(provision) => tx.query_row("SELECT EXISTS(SELECT 1 FROM stack_provisions WHERE id=?1 AND kind=?2 AND hold='setup' AND state='connecting' AND container_id=?3 AND (service_id IS NULL OR service_id=?4))", params![provision, input.kind, input.container, id], |r| r.get(0))?,
            // A Connected service never coexists with an installation or unfinished transfer of its kind.
            None => tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM stack_provisions WHERE kind=?1) AND NOT EXISTS(SELECT 1 FROM service_transfers WHERE kind=?1 AND state NOT IN ('review','complete','cancelled','returned'))", [input.kind], |r| r.get(0))?,
        };
        if !allowed {
            return Ok(false);
        }
        if input.kind.is_manager() {
            // A reused, disabled row is a different service: neither its defaults nor its
            // auto-delete consent carry over.
            tx.execute("DELETE FROM settings WHERE key='manager.retention.'||?1 AND EXISTS(SELECT 1 FROM manager_services WHERE id=?1 AND enabled=0)", [&id])?;
            tx.execute("UPDATE manager_services SET enabled=1,defaults='{}' WHERE id=?1 AND enabled=0", [&id])?;
        }
        tx.execute(
            &format!("INSERT INTO {table}(id,name,kind,container_id,container_name,port,url_base,access_revision,generation,credential,media_source,version,checked_at,engine,evidence,verified,operational) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,0) ON CONFLICT(id) DO UPDATE SET name=excluded.name,container_id=excluded.container_id,container_name=excluded.container_name,port=excluded.port,url_base=excluded.url_base,access_revision=excluded.access_revision,generation=excluded.generation,credential=excluded.credential,media_source=excluded.media_source,version=excluded.version,checked_at=excluded.checked_at,engine=excluded.engine,evidence=excluded.evidence,verified=excluded.verified,operational=0,error=NULL"),
            params![id, input.name.trim(), input.kind, input.container, endpoint.container_name, input.port, input.url_base, thelxinoe_core::id(), thelxinoe_core::id(), credential, endpoint.media_source, endpoint.version, now(), endpoint.engine, endpoint.evidence.to_string(), endpoint.running],
        )?;
        if !input.kind.is_manager() {
            tx.execute("UPDATE support_services SET native_url=?1 WHERE id=?2", params![input.native_url, id])?;
            tx.execute("DELETE FROM seerr_request_states WHERE service_id=?1", [&id])?;
        }
        let action = match (&input.setup, input.kind.is_manager()) {
            (None, _) => "connection.connect",
            (Some(_), true) => "manager.setup.register",
            (Some(_), false) => "support.setup.register",
        };
        tx.execute("INSERT INTO audit(actor_id,action,target,created_at) VALUES (?1,?2,?3,?4)", params![actor, action, id, now()])?;
        tx.commit()?;
        Ok(true)
    })
    .await
}

/// Record a read-only test. Success counts only for the container that was tested.
pub(super) async fn tested(
    db: &Database,
    service: &Service,
    version: Option<String>,
    error: Option<String>,
) -> anyhow::Result<()> {
    let (id, table, container) = (
        service.id.clone(),
        service.kind.table(),
        service.container.clone(),
    );
    db.write("managers.media_service.tested", move |db| {
        db.execute(
            &format!("UPDATE {table} SET checked_at=?1,error=?2,verified=(?2 IS NULL AND container_id=?4),version=COALESCE(?5,version) WHERE id=?3"),
            params![now(), error, id, container, version],
        )?;
        Ok(())
    })
    .await
}

/// Replace the credential of the exact connection that was loaded; an edit in between wins.
pub(super) async fn replace_credential(
    db: &Database,
    service: &Service,
    credential: Vec<u8>,
) -> anyhow::Result<bool> {
    let service = service.clone();
    db.write("managers.media_service.replace_credential", move |db| {
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let updated = tx.execute(
            &format!("UPDATE {} SET credential=?1,access_revision=?2 WHERE id=?3 AND container_id=?4 AND access_revision=?5", service.kind.table()),
            params![credential, id(), service.id, service.container, service.access_revision],
        )?;
        if updated != 1 {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO audit(actor_id,action,target,created_at) VALUES (NULL,'connection.credential_generated',?1,?2)",
            params![service.id, now()],
        )?;
        tx.commit()?;
        Ok(true)
    })
    .await
}
