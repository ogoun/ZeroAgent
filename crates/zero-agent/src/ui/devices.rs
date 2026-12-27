//! Remote browsers have independent credentials. Dropping an entry also
//! disconnects its live event streams. Owner invitations stay local.
use super::{Auth, Code, Credential, HeaderMap, Response, same, single};
pub(super) struct Devices {
    // Invalid cookies must not consume the owner's or another client's login budget.
    pub anonymous: super::FailureWindow,
    pub owner: Auth,
    pub clients: std::collections::HashMap<String, Auth>,
}

impl Auth {
    fn has_cookie(&self, headers: &HeaderMap) -> bool {
        self.launch.is_none()
            && single(headers, "cookie")
                .is_some_and(|s| s.split(';').any(|kv| same(kv.trim(), &self.cookie)))
    }
}

impl Devices {
    pub fn by_cookie(&mut self, headers: &HeaderMap) -> Option<&mut Auth> {
        if self.owner.has_cookie(headers) {
            return Some(&mut self.owner);
        }
        self.clients.values_mut().find(|p| p.has_cookie(headers))
    }

    pub fn authorize(
        &mut self,
        headers: &HeaderMap,
        method: Credential<'_>,
    ) -> Result<&mut Auth, Code> {
        let auth = if self.owner.has_cookie(headers) {
            &mut self.owner
        } else if let Some(client) = self.clients.values_mut().find(|p| p.has_cookie(headers)) {
            client
        } else {
            return Err(self.anonymous.reject());
        };
        auth.authenticate(headers, method)?;
        Ok(auth)
    }

    pub fn pair(&mut self, headers: &HeaderMap, input: &str) -> Result<Response, Code> {
        self.owner
            .authenticate(headers, Credential::Invitation(input))?;
        Ok(self.owner.signed_in())
    }
}
