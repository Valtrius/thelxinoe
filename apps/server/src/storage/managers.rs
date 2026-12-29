//! Database operations for managers.
use super::*;
use thelxinoe_database::Database;

pub(super) async fn list(db: &Database) -> anyhow::Result<Vec<Value>> {
    db.read("managers.list", |db| { let urls = access::launch_urls(db)?; let native = access::native_urls(db)?; Ok(db.prepare("SELECT id,name,kind,container_id,port,version,defaults,checked_at,error,url_base,COALESCE((SELECT value='true' FROM settings WHERE key='manager.retention.'||manager_services.id),EXISTS(SELECT 1 FROM stack_provisions WHERE service_id=manager_services.id AND origin='installed')),operational,verified,engine,container_name FROM manager_services WHERE enabled=1 ORDER BY kind,name")?.query_map([],|r|Ok(json!({"id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,"kind":r.get::<_,String>(2)?,"container_id":r.get::<_,String>(3)?,"port":r.get::<_,u16>(4)?,"version":r.get::<_,String>(5)?,"defaults":serde_json::from_str::<Value>(&r.get::<_,String>(6)?).unwrap_or(Value::Null),"checked_at":r.get::<_,i64>(7)?,"error":r.get::<_,Option<String>>(8)?,"url_base":r.get::<_,String>(9)?,"retention_enabled":r.get::<_,bool>(10)?,"operational":r.get::<_,bool>(11)?,"verified":r.get::<_,bool>(12)?,"engine":r.get::<_,String>(13)?,"container_name":r.get::<_,String>(14)?,"native_url":native.get(&r.get::<_,String>(0)?),"access_url":if r.get::<_,bool>(11)? {urls.get(&r.get::<_,String>(0)?)} else {None}})))?.collect::<rusqlite::Result<Vec<_>>>()?)}).await
}

pub(super) async fn defaults(
    db: &Database,
    id: String,
    input: Defaults,
    p: thelxinoe_core::Principal,
) -> anyhow::Result<()> {
    db.write("managers.defaults", move|db|{let tx=db.transaction()?;tx.execute("UPDATE manager_services SET defaults=?1,generation=?3 WHERE id=?2",params![serde_json::to_string(&input)?,id,thelxinoe_core::id()])?;connections::retry_requests(&tx,&id)?;tx.execute("INSERT INTO audit(actor_id,action,target,created_at) VALUES (?1,'manager.defaults',?2,?3)",params![p.user.id,id,now()])?;tx.commit()?;Ok(())}).await
}

pub(super) async fn initialize_defaults(
    db: &Database,
    key: String,
    input: Defaults,
) -> anyhow::Result<()> {
    db.write("managers.initialize_defaults", move |db| {
        let tx = db.transaction()?;
        tx.execute(
            "UPDATE manager_services SET defaults=?1,generation=?2 WHERE id=?3",
            params![serde_json::to_string(&input)?, id(), key],
        )?;
        connections::retry_requests(&tx, &key)?;
        tx.commit()?;
        Ok(())
    })
    .await
}

/// Whether Thelxinoe installed or took over this service, or another of its kind.
pub(super) async fn provisioned(db: &Database, service: &Service) -> anyhow::Result<bool> {
    let (id, kind) = (service.id.clone(), service.kind);
    db.read("managers.provisioned", move |db| {
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM stack_provisions WHERE service_id=?1 OR kind=?2)",
            params![id, kind],
            |r| r.get(0),
        )?)
    })
    .await
}

/// Point a Connected service at its verified recreated container.
pub(super) async fn follow(
    db: &Database,
    key: String,
    previous: String,
    container: String,
) -> anyhow::Result<bool> {
    db.write("managers.follow", move |db| {
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut changed = 0;
        for table in ["manager_services", "support_services"] {
            // Generations stay unchanged: the recreated container keeps the same configuration
            // and storage, so in-flight work against this service remains valid.
            // The caller revalidated the recreated container's API identity with the saved credential.
            changed += tx.execute(&format!("UPDATE {table} SET container_id=?1,verified=1,checked_at=?4,error=NULL,evidence=json_set(evidence,'$.container.id',?1) WHERE id=?2 AND container_id=?3 AND NOT EXISTS(SELECT 1 FROM stack_provisions WHERE service_id=?2 OR kind={table}.kind) AND NOT EXISTS(SELECT 1 FROM service_transfers WHERE service_id=?2 AND state NOT IN ('review','complete','cancelled','returned')) AND NOT EXISTS(SELECT 1 FROM manager_services WHERE container_id=?1 UNION ALL SELECT 1 FROM support_services WHERE container_id=?1)"), params![container, key, previous, now()])?;
        }
        if changed == 1 {
            tx.execute("INSERT INTO audit(actor_id,action,target,created_at) VALUES (NULL,'service.container.follow',?1,?2)", params![key, now()])?;
        }
        tx.commit()?;
        Ok(changed == 1)
    })
    .await
}

pub(super) async fn owned_here(key: String, db: &Database) -> anyhow::Result<bool> {
    db.read("managers.owned_here", move |db| {
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM stack_provisions WHERE service_id=?1)",
            [key],
            |r| r.get::<_, bool>(0),
        )?)
    })
    .await
}

pub(super) async fn installed_here(key: String, db: &Database) -> anyhow::Result<bool> {
    db.read("managers.installed_here", move|db|Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM stack_provisions WHERE service_id=?1 AND origin='installed')",[key],|r|r.get::<_,bool>(0))?)).await
}

pub(super) async fn support_native_host(
    db: &Database,
    key: String,
) -> anyhow::Result<Option<String>> {
    db.read("managers.support_native_host", move |db| {
        Ok(db
            .query_row(
                "SELECT native_url FROM support_services WHERE id=?1",
                [key],
                |r| r.get(0),
            )
            .optional()?)
    })
    .await
}
