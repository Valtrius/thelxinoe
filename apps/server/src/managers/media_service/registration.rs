use super::*;

/// A connection to save, as the administrator or an installation describes it.
pub(in crate::managers) struct Registration {
    pub(in crate::managers) name: String,
    pub(in crate::managers) kind: Kind,
    pub(in crate::managers) container: String,
    pub(in crate::managers) port: u16,
    pub(in crate::managers) credentials: Credentials,
    pub(in crate::managers) url_base: String,
    /// Where the administrator opens a support service's own interface.
    pub(in crate::managers) native_url: String,
    /// A stopped container can only be registered after the administrator accepts that.
    pub(in crate::managers) allow_unverified: bool,
    /// The installation registering its own new container under its setup hold.
    pub(in crate::managers) setup: Option<String>,
}

/// Verify a connection and save it. Returns the service's id, kept from an earlier
/// connection of its kind.
pub(in crate::managers) async fn register(
    state: &AppState,
    input: Registration,
    actor: String,
) -> Result<String> {
    let kind = input.kind;
    if input.name.trim().is_empty() || input.name.len() > 100 {
        return Err(ApiError::bad("Enter a name of up to 100 characters"));
    }
    kind.accept(&input.credentials)?;
    if !access::valid_native_url(&input.native_url) {
        return Err(ApiError::bad(
            "Enter the UI address as an http(s) URL without a username, password, query or fragment",
        ));
    }
    let _guard = state.managers.guard.service(&kind).await;
    let endpoint = inspect(
        state,
        kind,
        &input.container,
        input.port,
        &input.url_base,
        &input.credentials,
        input.allow_unverified,
    )
    .await?;
    let id = storage::registered(&state.db, kind)
        .await?
        .unwrap_or_else(id);
    let credential = input.credentials.seal(state, kind, &id)?;
    if !storage::register(&state.db, id.clone(), input, endpoint, credential, actor).await? {
        return Err(ApiError::conflict(format!(
            "Thelxinoe is installing, transferring or managing another {}; finish or remove that installation first",
            kind.label()
        )));
    }
    if kind.is_manager() {
        state.managers.libraries.wake.notify_one();
    }
    Ok(id)
}
