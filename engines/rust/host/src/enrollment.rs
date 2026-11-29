use crate::{
    identity::{certificate, Identity},
    pairing::Pair,
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use rand::{rngs::OsRng, RngCore};
use rsa::pkcs1v15::{Signature, SigningKey, VerifyingKey};
use rsa::pkcs8::DecodePublicKey;
use rsa::signature::{SignatureEncoding, Signer, Verifier};
use rsa::RsaPublicKey;
use sha2::Sha256;
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{mpsc, Mutex},
    time::{Duration, Instant},
};
use uuid::Uuid;
use x509_parser::parse_x509_certificate;
use zeroize::Zeroizing;

pub type Query = HashMap<String, String>;
const DEADLINE: Duration = Duration::from_secs(120);

struct Attempt {
    nonce: Uuid,
    client_id: String,
    address: IpAddr,
    expires: Instant,
    pem: String,
    crypto: Pair,
    pin: Option<mpsc::SyncSender<Zeroizing<String>>>,
}

#[derive(Default)]
pub struct Enrollment(Mutex<Option<Attempt>>);

impl Enrollment {
    pub fn approve(&self, nonce: &str, pin: &str) -> Result<()> {
        ensure!(
            pin.len() == 4 && pin.bytes().all(|b| b.is_ascii_digit()),
            "expected four digits"
        );
        let mut slot = self.0.lock().unwrap();
        let attempt = slot.as_mut().context("no pending request")?;
        ensure!(
            attempt.nonce == Uuid::parse_str(nonce)? && Instant::now() < attempt.expires,
            "request expired"
        );
        attempt
            .pin
            .take()
            .context("PIN already submitted")?
            .send(Zeroizing::new(pin.to_owned()))
            .map_err(|_| anyhow!("client left"))
    }

    pub fn handle(
        &self,
        host: &Identity,
        addr: IpAddr,
        q: &Query,
    ) -> Result<(&'static str, String)> {
        let client_id = q
            .get("uniqueid")
            .filter(|s| !s.is_empty() && s.len() <= 128)
            .context("missing client ID")?;
        if q.get("phrase").map(String::as_str) == Some("getservercert") {
            return self.start(host, addr, client_id, q);
        }
        let mut slot = self.0.lock().unwrap();
        let active = slot.as_ref().context("missing request")?;
        ensure!(
            active.client_id == *client_id && active.address == addr,
            "unexpected peer"
        );
        let mut a = slot.take().unwrap();
        ensure!(
            Instant::now() < a.expires && a.pin.is_none(),
            "request unavailable"
        );
        let result = if let Some(value) = q.get("clientchallenge") {
            let mut random = Zeroizing::new([0u8; 32]);
            OsRng.fill_bytes(random.as_mut());
            let answer = a
                .crypto
                .respond(&fixed(value)?, &host.signature, &random)
                .context("unexpected challenge")?;
            ("challengeresponse", hex::encode(answer))
        } else if let Some(value) = q.get("serverchallengeresp") {
            let secret = Zeroizing::new(
                a.crypto
                    .receive_proof(&fixed(value)?)
                    .context("unexpected proof")?,
            );
            let signature =
                SigningKey::<Sha256>::new(host.signing_key.clone()).sign(secret.as_ref());
            let mut answer = Zeroizing::new(secret.to_vec());
            answer.extend_from_slice(&signature.to_vec());
            ("pairingsecret", hex::encode(answer.as_slice()))
        } else if let Some(value) = q.get("clientpairingsecret") {
            let signed = Zeroizing::new(hex::decode(value)?);
            ensure!(signed.len() > 16, "invalid proof length");
            let (secret, sig) = signed.split_at(16);
            let der = certificate(a.pem.as_bytes())?;
            let (_, cert) =
                parse_x509_certificate(&der).map_err(|_| anyhow!("invalid certificate"))?;
            let key = RsaPublicKey::from_public_key_der(cert.public_key().raw)?;
            let valid = VerifyingKey::<Sha256>::new(key)
                .verify(secret, &Signature::try_from(sig)?)
                .is_ok();
            ensure!(
                a.crypto
                    .finish(&cert.signature_value.data, secret.try_into()?, valid),
                "pairing rejected"
            );
            host.authorize(&a.pem)?;
            return Ok(("", String::new()));
        } else {
            bail!("unknown pairing phase");
        };
        *slot = Some(a);
        Ok(result)
    }

    fn start(
        &self,
        host: &Identity,
        addr: IpAddr,
        client_id: &str,
        q: &Query,
    ) -> Result<(&'static str, String)> {
        let salt = fixed(q.get("salt").context("missing salt")?)?;
        let pem = String::from_utf8(hex::decode(
            q.get("clientcert").context("missing certificate")?,
        )?)?;
        let der = certificate(pem.as_bytes())?;
        let (_, cert) = parse_x509_certificate(&der).map_err(|_| anyhow!("invalid certificate"))?;
        RsaPublicKey::from_public_key_der(cert.public_key().raw)?;
        let nonce = Uuid::new_v4();
        let (send, recv) = mpsc::sync_channel(1);
        {
            let mut slot = self.0.lock().unwrap();
            ensure!(
                slot.as_ref().is_none_or(|a| a.expires <= Instant::now()),
                "pairing in progress"
            );
            *slot = Some(Attempt {
                nonce,
                client_id: client_id.into(),
                address: addr,
                expires: Instant::now() + DEADLINE,
                pem,
                crypto: Pair::default(),
                pin: Some(send),
            });
        }
        println!("Pairing request {nonce}. Enter {nonce} followed by the PIN shown on the client.");
        let pin = recv.recv_timeout(DEADLINE).context("PIN timed out")?;
        let mut slot = self.0.lock().unwrap();
        let a = slot.as_mut().context("request expired")?;
        ensure!(
            a.nonce == nonce && a.expires > Instant::now() && a.crypto.begin(&salt, pin.as_bytes()),
            "request expired"
        );
        Ok(("plaincert", hex::encode(&host.public_pem)))
    }
}

fn fixed<const N: usize>(hex_value: &str) -> Result<[u8; N]> {
    let mut out = [0; N];
    hex::decode_to_slice(hex_value, &mut out)?;
    Ok(out)
}
