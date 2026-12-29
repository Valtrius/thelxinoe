use super::*;
use thelxinoe_database::Database;

pub(super) struct Saved {
    pub(super) container: String,
    pub(super) port: u16,
    pub(super) url_base: String,
    pub(super) credential: Vec<u8>,
    pub(super) endpoint: media_service::Endpoint,
}
pub(super) async fn save(
    db: &Database,
    service: Service,
    saved: Saved,
    actor: String,
) -> anyhow::Result<bool> {
    db.write("managers.connection_settings.save",move |db| {
        let tx=db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Connected services may move to another container. Owned services may only correct
        // credentials of their own released container. Never onto a container another service uses.
        let ready:bool=tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM stack_provisions WHERE kind=?1 AND (state!='complete' OR hold IS NOT NULL OR container_id IS NOT ?2 OR ?2 IS NOT ?3)) AND NOT EXISTS(SELECT 1 FROM service_transfers WHERE kind=?1 AND state NOT IN ('review','complete','cancelled','returned')) AND NOT EXISTS(SELECT 1 FROM service_updates WHERE service_id IN (SELECT id FROM stack_provisions WHERE kind=?1) AND state NOT IN ('committed','rolled-back','blocked')) AND NOT EXISTS(SELECT 1 FROM manager_services WHERE container_id=?3 AND id!=?4 UNION ALL SELECT 1 FROM support_services WHERE container_id=?3 AND id!=?4)",params![service.kind,service.container,saved.container,service.id],|r|r.get(0))?;
        if !ready {return Ok(false);}
        let updated=tx.execute(&format!("UPDATE {} SET port=?1,url_base=?2,credential=?3,media_source=?4,version=?5,checked_at=?6,error=NULL,generation=?7,access_revision=?8,container_id=?11,container_name=?12,verified=?13,engine=?14,evidence=?15 WHERE id=?9 AND container_id=?10",service.kind.table()),params![saved.port,saved.url_base,saved.credential,saved.endpoint.media_source,saved.endpoint.version,now(),id(),id(),service.id,service.container,saved.container,saved.endpoint.container_name,saved.endpoint.running,saved.endpoint.engine,saved.endpoint.evidence.to_string()])?;
        if updated!=1 {return Ok(false);}
        tx.execute("INSERT INTO audit(actor_id,action,target,created_at) VALUES (?1,'connection.edit',?2,?3)",params![actor,service.id,now()])?;
        tx.commit()?;Ok(true)
    }).await
}
