use aitvaras_tools::{McpSecrets, SecretWriteError};
use security_framework::passwords::{get_generic_password, set_generic_password};
use uuid::Uuid;
use zeroize::Zeroizing;

const SERVICE: &str = "app.aitvaras.next.mcp";

#[derive(Debug)]
pub(crate) struct Keychain;

impl McpSecrets for Keychain {
    fn get(&self, server: Uuid, setting: &str) -> Option<Zeroizing<String>> {
        let account = format!("{server}/{setting}");
        let bytes = Zeroizing::new(get_generic_password(SERVICE, &account).ok()?);
        Some(Zeroizing::new(std::str::from_utf8(&bytes).ok()?.to_owned()))
    }

    fn save(&self, server: Uuid, setting: &str, value: &str) -> Result<(), SecretWriteError> {
        let account = format!("{server}/{setting}");
        set_generic_password(SERVICE, &account, value.as_bytes()).map_err(|_| SecretWriteError)
    }
}
