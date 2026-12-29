//! Database operations for managers.support.
use super::*;
use thelxinoe_database::Database;

pub(super) async fn list(db: &Database) -> anyhow::Result<Vec<Value>> {
    db.read("managers.support.list", |db| { let urls = access::launch_urls(db)?; let native = access::native_urls(db)?; Ok(db.prepare("SELECT id,name,kind,version,native_url,checked_at,error,container_id,port,url_base,operational,verified,engine,container_name FROM support_services ORDER BY kind,name")?.query_map([],|r|Ok(json!({"id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,"kind":r.get::<_,String>(2)?,"version":r.get::<_,String>(3)?,"native_url":native.get(&r.get::<_,String>(0)?).cloned().unwrap_or(r.get::<_,String>(4)?),"checked_at":r.get::<_,i64>(5)?,"error":r.get::<_,Option<String>>(6)?,"container_id":r.get::<_,String>(7)?,"port":r.get::<_,u16>(8)?,"url_base":r.get::<_,String>(9)?,"operational":r.get::<_,bool>(10)?,"verified":r.get::<_,bool>(11)?,"engine":r.get::<_,String>(12)?,"container_name":r.get::<_,String>(13)?,"access_url":if r.get::<_,bool>(10)? {urls.get(&r.get::<_,String>(0)?)} else {None}})))?.collect::<rusqlite::Result<Vec<_>>>()?)}).await
}

pub(super) async fn operational_health_read_support_services(
    db: &Database,
) -> anyhow::Result<Vec<(String, String)>> {
    db.read(
        "managers.support.operational_health_read_support_services",
        |db| {
            Ok(db
                .prepare(
                    "SELECT id,kind FROM support_services WHERE kind IN ('prowlarr','nzbget') AND operational=1",
                )?
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        },
    )
    .await
}

pub(super) async fn operational_health_write_settings(
    items: Vec<Value>,
    db: &Database,
) -> anyhow::Result<()> {
    db.write("managers.support.operational_health_write_settings", move|db|{db.execute("INSERT INTO settings VALUES ('operations.support',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[json!({"items":items,"checked_at":now()}).to_string()])?;Ok(())}).await
}

pub(super) async fn inspect(
    db: &Database,
    key: String,
    error: Option<String>,
) -> anyhow::Result<()> {
    db.write("managers.support.inspect", move |db| {
        db.execute(
            "UPDATE support_services SET checked_at=?1,error=?2 WHERE id=?3",
            params![now(), error, key],
        )?;
        Ok(())
    })
    .await
}

pub(super) async fn action(
    db: &Database,
    action: String,
    p: thelxinoe_core::Principal,
    service: String,
) -> anyhow::Result<()> {
    db.write("managers.support.action", move |db| {
        db.execute(
            "INSERT INTO audit(actor_id,action,target,created_at) VALUES (?1,?2,?3,?4)",
            params![p.user.id, format!("support.{}", action), service, now()],
        )?;
        Ok(())
    })
    .await
}
