//! A second browser uses an independent one-time invitation and credentials.
//! Dropping its sender revokes live event streams and terminal sockets.
use super::settings::response;
use super::{Auth, Code, Credential, HeaderMap, Response, Shared, State, TTL, same, single};
use qrcodegen::{QrCode, QrCodeEcc};
use serde::Deserialize;
use serde_json::json;

pub(super) struct Devices {
    // Invalid cookies must not consume the owner's or the phone's login budget.
    pub anonymous: super::FailureWindow,
    pub owner: Auth,
    pub phone: Option<Auth>,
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
        self.phone.as_mut().filter(|p| p.has_cookie(headers))
    }

    pub fn authorize(
        &mut self,
        headers: &HeaderMap,
        method: Credential<'_>,
    ) -> Result<&mut Auth, Code> {
        let auth = if self.owner.has_cookie(headers) {
            &mut self.owner
        } else if let Some(phone) = self.phone.as_mut().filter(|p| p.has_cookie(headers)) {
            phone
        } else {
            return Err(self.anonymous.reject());
        };
        auth.authenticate(headers, method)?;
        Ok(auth)
    }

    pub fn pair(&mut self, headers: &HeaderMap, input: &str) -> Result<Response, Code> {
        let (auth, raw) = if let Some(raw) = input.strip_prefix("phone-") {
            if self.owner.has_cookie(headers) {
                return Err(Code::CONFLICT);
            }
            (self.phone.as_mut().ok_or(Code::UNAUTHORIZED)?, raw)
        } else {
            (&mut self.owner, input)
        };
        auth.authenticate(headers, Credential::Invitation(raw))?;
        Ok(auth.signed_in())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Request {
    Status,
    Poll,
    Invite,
    Revoke,
}

pub(super) async fn manage(
    State(app): State<Shared>,
    headers: HeaderMap,
    input: String,
) -> Result<Response, Code> {
    let request: Request = serde_json::from_str(&input).map_err(|_| Code::BAD_REQUEST)?;
    let mut devices = app.auth.lock().map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
    if devices
        .phone
        .as_ref()
        .is_some_and(|p| p.has_cookie(&headers))
    {
        devices.authorize(&headers, Credential::Tab)?;
        return if matches!(request, Request::Status) {
            Ok(response(json!({"secondary":true})))
        } else {
            Err(Code::FORBIDDEN)
        };
    }
    devices.owner.authenticate(&headers, Credential::Tab)?;
    if matches!(request, Request::Revoke)
        || devices
            .phone
            .as_ref()
            .is_some_and(|p| p.launch.is_some() && p.created.elapsed() >= TTL)
    {
        devices.phone = None;
    }
    if matches!(request, Request::Invite) {
        if devices.phone.as_ref().is_some_and(|p| p.launch.is_none()) {
            return Err(Code::CONFLICT);
        }
        let port = app
            .host
            .parse::<std::net::SocketAddr>()
            .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
            .port();
        let mut phone = Auth::new(port).map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
        phone.instance.clone_from(&devices.owner.instance);
        devices.phone = Some(phone);
    }
    let Some(phone) = devices.phone.as_ref() else {
        return Ok(response(json!({"paired":false})));
    };
    let Some(raw) = &phone.launch else {
        return Ok(response(
            json!({"paired":true,"online":phone.viewers.receiver_count()>0}),
        ));
    };
    let (link, code) = raw.split_once('.').ok_or(Code::INTERNAL_SERVER_ERROR)?;
    let remaining = TTL.saturating_sub(phone.created.elapsed()).as_secs();
    if matches!(request, Request::Poll) {
        return Ok(response(json!({"pending":true, "remaining":remaining})));
    }
    let url = format!("{}/#phone-{link}", app.origin);
    let code = code.to_owned();
    drop(devices);
    // Render locally. No PIN in the URL or bitmap, no external image service.
    let qr =
        QrCode::encode_text(&url, QrCodeEcc::Medium).map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
    let rows: Vec<String> = (0..qr.size())
        .map(|y| {
            (0..qr.size())
                .map(|x| if qr.get_module(x, y) { '1' } else { '0' })
                .collect()
        })
        .collect();
    Ok(response(
        json!({"url":url,"code":code,"rows":rows,"remaining":remaining}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn phone_is_one_time_and_revoking_it_preserves_the_owner() {
        let mut owner = Auth::new(0).unwrap();
        owner.launch = None;
        let mut headers = HeaderMap::new();
        headers.insert("cookie", owner.cookie.parse().unwrap());
        headers.insert("x-zeroagent", owner.proof.parse().unwrap());
        let phone = Auth::new(0).unwrap();
        let launch = format!("phone-{}", phone.launch.as_ref().unwrap());
        let mut phone_headers = HeaderMap::new();
        phone_headers.insert("cookie", phone.cookie.parse().unwrap());
        phone_headers.insert("x-zeroagent", phone.proof.parse().unwrap());
        let stream = phone.viewers.subscribe();
        let mut d = Devices {
            anonymous: Default::default(),
            owner,
            phone: Some(phone),
        };
        assert_eq!(d.pair(&headers, &launch).err(), Some(Code::CONFLICT));
        assert!(d.by_cookie(&phone_headers).is_none());
        assert!(d.pair(&HeaderMap::new(), &launch).is_ok());
        assert_eq!(
            d.pair(&HeaderMap::new(), &launch).err(),
            Some(Code::UNAUTHORIZED)
        );
        assert!(d.authorize(&phone_headers, Credential::Tab).is_ok());
        d.phone = None;
        assert!(stream.has_changed().is_err());
        assert!(d.by_cookie(&phone_headers).is_none());
        assert!(d.authorize(&headers, Credential::Tab).is_ok());
    }
    #[test]
    fn unrelated_guests_cannot_consume_the_pairing_budget() {
        let mut d = Devices {
            owner: Auth::new(0).unwrap(),
            phone: None,
            anonymous: Default::default(),
        };
        let empty = HeaderMap::new();
        for _ in 0..6 {
            assert_eq!(
                d.authorize(&empty, Credential::Tab).err(),
                Some(Code::UNAUTHORIZED)
            );
        }
        assert_eq!(
            d.authorize(&empty, Credential::Tab).err(),
            Some(Code::TOO_MANY_REQUESTS)
        );
        let launch = d.owner.launch.clone().unwrap();
        assert!(d.pair(&empty, &launch).is_ok());
        d.anonymous.since = Some(std::time::Instant::now() - std::time::Duration::from_secs(31));
        assert_eq!(
            d.authorize(&empty, Credential::Tab).err(),
            Some(Code::UNAUTHORIZED)
        );
    }

    #[test]
    fn expired_invitation_does_not_consume_the_owner_ticket() {
        let mut phone = Auth::new(0).unwrap();
        phone.created -= TTL;
        let launch = format!("phone-{}", phone.launch.as_ref().unwrap());
        let mut d = Devices {
            anonymous: Default::default(),
            owner: Auth::new(0).unwrap(),
            phone: Some(phone),
        };
        assert_eq!(
            d.pair(&HeaderMap::new(), &launch).err(),
            Some(Code::UNAUTHORIZED)
        );
        assert!(d.owner.launch.is_some());
    }
}
