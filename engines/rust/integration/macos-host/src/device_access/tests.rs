use super::authority::Authority;
use super::storage::{is_token, Password, P256_SPKI};
use super::types::{
    Approval, Challenge, Channel, ChannelRoute, Decision, Enrollment, Outcome, TrustedDevice,
    ATTEMPTS_PER_WINDOW,
};
use super::wire::{read_frame, write_frame, ChallengeResponse, Proof, Reply};
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::{
    rand::SystemRandom,
    signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING},
};
use serde_json::{json, Value};
use std::{fs, os::unix::fs::PermissionsExt, time::Instant};
use uuid::Uuid;

struct Signer(EcdsaKeyPair);

impl Signer {
    fn new() -> Self {
        let random = SystemRandom::new();
        let pkcs8 =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &random).unwrap();
        Self(
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &random)
                .unwrap(),
        )
    }

    fn proof(
        &self,
        host: &Authority,
        challenge: &Challenge,
        channel: Channel,
        password: Option<&str>,
        approve: bool,
    ) -> Proof {
        let mut spki = P256_SPKI.to_vec();
        spki.extend_from_slice(self.0.public_key().as_ref());
        let transcript = format!(
            "piulink-device-access-v1\n{}\n{}\n{}",
            host.host_pin(),
            challenge.nonce,
            hex::encode_upper(channel.owner)
        );
        let signature = self
            .0
            .sign(&SystemRandom::new(), transcript.as_bytes())
            .unwrap();
        Proof {
            key: Some(STANDARD.encode(spki)),
            signature: Some(STANDARD.encode(signature.as_ref())),
            name: Some(" Mac 客户端 ".to_owned()),
            password: password.map(str::to_owned),
            invitation: None,
            request_approval: approve,
            direct_address: true,
        }
    }
}

fn channel(owner: u8, remote: &str) -> Channel {
    Channel {
        owner: [owner; 32],
        local: "127.0.0.1".parse().unwrap(),
        remote: remote.parse().unwrap(),
        route: ChannelRoute::Lan,
    }
}

fn rejected(outcome: Outcome, expected: &str) {
    let Outcome::Reply(reply) = outcome else {
        panic!("unexpected authorization")
    };
    assert_eq!(reply.status, expected);
    assert!(reply.launch_permit.is_none());
}

fn enrollment(outcome: Outcome) -> Enrollment {
    let Outcome::Enrollment(grant) = outcome else {
        panic!("expected enrollment")
    };
    grant
}

fn approval(outcome: Outcome) -> Approval {
    let Outcome::Approval(request) = outcome else {
        panic!("expected owner approval")
    };
    request
}

fn invitation_proof(
    host: &Authority,
    signer: &Signer,
    client: Channel,
    secret: &[u8],
    request_approval: bool,
) -> (Challenge, Proof) {
    let challenge = host.begin(client, true).unwrap();
    let mut proof = signer.proof(host, &challenge, client, None, request_approval);
    proof.direct_address = false;
    proof.invitation = Some(STANDARD.encode(secret));
    (challenge, proof)
}

#[test]
fn frame_matches_windows_fields_and_rejects_oversize_or_excess_depth() {
    let nonce = "EF".repeat(32);
    let mut bytes = Vec::new();
    write_frame(
        &mut bytes,
        &ChallengeResponse {
            nonce: Some(&nonce),
        },
    )
    .unwrap();
    assert_eq!(
        u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize,
        bytes.len() - 4
    );
    assert_eq!(
        read_frame::<Value>(&mut bytes.as_slice()).unwrap(),
        json!({"nonce":nonce})
    );

    bytes.clear();
    write_frame(
        &mut bytes,
        &json!({
            "key": "AA==",
            "signature": "AA==",
            "name": r#"test {} ""#,
            "requestApproval": true,
            "directAddress": true
        }),
    )
    .unwrap();
    let proof: Proof = read_frame(&mut bytes.as_slice()).unwrap();
    assert!(proof.request_approval && proof.direct_address);
    assert_eq!(proof.name.as_deref(), Some(r#"test {} ""#));

    assert!(read_frame::<Proof>(&mut &(4097u32.to_be_bytes())[..]).is_err());
    assert!(read_frame::<Proof>(&mut &b"\0\0\0\x02{"[..]).is_err());
    bytes.clear();
    write_frame(&mut bytes, &json!({"nested": [[[[[]]]]]})).unwrap();
    assert!(read_frame::<Proof>(&mut bytes.as_slice()).is_err());
    bytes.clear();
    write_frame(
        &mut bytes,
        &Reply {
            status: "Authorized",
            launch_permit: Some("AB".repeat(32)),
            method: Some("once"),
        },
    )
    .unwrap();
    assert_eq!(
        read_frame::<Value>(&mut bytes.as_slice()).unwrap(),
        json!({
            "status":"Authorized","launchPermit":"AB".repeat(32),"method":"once"
        })
    );
}

#[test]
fn password_enrollment_uses_private_storage_and_one_observed_route() {
    let profile = tempfile::tempdir().unwrap();
    let host = Authority::open(profile.path(), b"host spki").unwrap();
    let client = channel(1, "127.0.0.1");
    let signer = Signer::new();
    assert!(host.enabled());
    assert!(!host.has_password());
    assert!(host.begin(client, false).is_none());
    assert!(host.begin(client, true).is_some());
    assert!(host.configure(false, None).is_err());
    host.configure(true, Some("Long password 你好")).unwrap();
    let mut external = client;
    external.route = ChannelRoute::Unavailable;
    assert!(host.begin(external, true).is_none());

    let challenge = host.begin(client, false).unwrap();
    rejected(
        host.evaluate(
            &challenge,
            signer.proof(&host, &challenge, client, None, false),
        )
        .unwrap(),
        "PasswordRequired",
    );
    let challenge = host.begin(client, false).unwrap();
    let wrong = signer.proof(&host, &challenge, client, Some("incorrect password"), false);
    rejected(
        host.evaluate(&challenge, wrong).unwrap(),
        "PasswordRejected",
    );

    let challenge = host.begin(client, false).unwrap();
    let proof = signer.proof(&host, &challenge, client, Some("Long password 你好"), false);
    let grant = enrollment(host.evaluate(&challenge, proof).unwrap());
    rejected(
        host.evaluate(
            &challenge,
            signer.proof(&host, &challenge, client, None, false),
        )
        .unwrap(),
        "ProofRejected",
    );
    let reply = host
        .enroll(grant, |label| {
            assert_eq!(label, "Mac 客户端");
            // A caller may safely recheck server settings in this callback.
            assert!(host.enabled());
            Ok(())
        })
        .unwrap();
    assert_eq!(reply.method, Some("password"));
    let token = reply.launch_permit.unwrap();
    assert!(is_token(&token));

    let request = Uuid::new_v4();
    let different = Uuid::new_v4();
    assert!(!host.consume(&token, client, request));
    assert!(!host.reserve(&token, channel(2, "127.0.0.1"), request));
    assert!(!host.reserve(&token, channel(1, "127.0.0.2"), request));
    let mut other_local = client;
    other_local.local = "127.0.0.2".parse().unwrap();
    assert!(!host.reserve(&token, other_local, request));
    assert!(host.reserve(&token, client, request));
    assert!(host.reserve(&token, client, request));
    assert!(!host.reserve(&token, client, different));
    assert!(!host.consume(&token, client, different));
    assert!(host.consume(&token, client, request));
    assert!(!host.consume(&token, client, request));

    let path = profile.path().join("device-access.json");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(!fs::read_to_string(&path).unwrap().contains("Long password"));
    drop(host);
    let host = Authority::open(profile.path(), b"host spki").unwrap();
    assert!(host.enabled() && host.has_password());
    assert!(!host.reserve(&token, client, request));
    assert!(Authority::open(profile.path(), b"different host").is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(Authority::open(profile.path(), b"host spki").is_err());
}

#[test]
fn password_matches_the_independent_windows_parameter_vector() {
    let verifier = Password {
        salt: std::array::from_fn(|index| index as u8),
        hash: hex::decode("6722fa83997f8c74c1e701a2339b9198dc48ec036310c8ca3cf3d532f2240973")
            .unwrap()
            .try_into()
            .unwrap(),
    };
    assert!(verifier.matches("互操作 Password 7"));
    assert!(!verifier.matches("互操作 Password 8"));
}

#[test]
fn owner_approval_once_trust_timeout_and_revoke_are_distinct() {
    let profile = tempfile::tempdir().unwrap();
    let host = Authority::open(profile.path(), b"owner host").unwrap();
    host.configure(true, None).unwrap();
    let client = channel(6, "192.168.1.10");
    let key = Signer::new();
    assert!(host.begin(client, false).is_none());
    let request = || {
        let challenge = host.begin(client, true).unwrap();
        let proof = key.proof(&host, &challenge, client, None, true);
        approval(host.evaluate(&challenge, proof).unwrap())
    };

    let pending = request();
    assert!(!pending.can_trust);
    assert_eq!(pending.name, "Mac 客户端");
    assert!(is_token(&pending.fingerprint));
    let fingerprint = pending.fingerprint.clone();
    let grant = enrollment(host.decide(pending, Decision::Once).unwrap());
    let once = host.enroll(grant, |_| Ok(())).unwrap();
    assert_eq!(once.method, Some("once"));

    rejected(host.decide(request(), Decision::Deny).unwrap(), "Declined");
    rejected(host.decide(request(), Decision::Trust).unwrap(), "Declined");
    let persistent = request();
    host.state
        .lock()
        .unwrap()
        .entries
        .get_mut(&persistent.id)
        .unwrap()
        .expires = Instant::now();
    assert!(host.approval_pending(&persistent));
    host.clear_pending();
    rejected(
        host.decide(persistent, Decision::Once).unwrap(),
        "ApprovalInterrupted",
    );

    host.configure(true, Some("TrustPass-1")).unwrap();
    let grant = enrollment(host.decide(request(), Decision::Once).unwrap());
    let enrolled = host.enroll(grant, |_| Ok(())).unwrap();
    assert_eq!(enrolled.method, Some("once"));
    host.grant_trust(&fingerprint).unwrap();
    let reloaded = Authority::open(profile.path(), b"owner host").unwrap();
    let challenge = reloaded.begin(client, true).unwrap();
    let proof = key.proof(&reloaded, &challenge, client, None, false);
    let grant = enrollment(reloaded.evaluate(&challenge, proof).unwrap());
    let trusted = reloaded.enroll(grant, |_| Ok(())).unwrap();
    assert_eq!(trusted.method, Some("trusted"));
    drop(reloaded);

    host.revoke(client.owner).unwrap();
    assert!(!host.reserve(&trusted.launch_permit.unwrap(), client, Uuid::new_v4()));
    drop(host);
    let host = Authority::open(profile.path(), b"owner host").unwrap();
    let challenge = host.begin(client, true).unwrap();
    rejected(
        host.evaluate(
            &challenge,
            key.proof(&host, &challenge, client, None, false),
        )
        .unwrap(),
        "PasswordRequired",
    );
}

#[test]
fn revoking_remembered_trust_clears_grants_without_erasing_the_certificate_binding() {
    let profile = tempfile::tempdir().unwrap();
    let host = Authority::open(profile.path(), b"trust fixture").unwrap();
    host.configure(true, Some("TrustPass-1")).unwrap();
    let client = channel(6, "192.168.1.10");
    let other = channel(7, "192.168.1.11");
    let key = Signer::new();
    let other_key = Signer::new();
    let remember = |channel, signer: &Signer, name: &str| {
        let request = host.begin(channel, true).unwrap();
        let mut proof = signer.proof(&host, &request, channel, None, true);
        proof.name = Some(name.to_owned());
        let allow = approval(host.evaluate(&request, proof).unwrap());
        let fingerprint = allow.fingerprint.clone();
        let enrolled = enrollment(host.decide(allow, Decision::Once).unwrap());
        let reply = host.enroll(enrolled, |_| Ok(())).unwrap();
        assert_eq!(reply.method, Some("once"));
        host.grant_trust(&fingerprint).unwrap();
        (fingerprint, reply.launch_permit.unwrap())
    };
    let (fingerprint, permit) = remember(client, &key, "Client A");
    let (other_fingerprint, other_permit) = remember(other, &other_key, "Client B");
    assert_eq!(host.trusted_devices().len(), 2);
    let request = Uuid::new_v4();
    assert!(host.reserve(&permit, client, request));
    let challenge = host.begin(client, true).unwrap();
    let proof = key.proof(&host, &challenge, client, None, false);
    let stale_grant = enrollment(host.evaluate(&challenge, proof).unwrap());
    let waiting = host.begin(client, true).unwrap();

    assert!(host.revoke_trust("not a fingerprint").is_err());
    assert_eq!(host.revoke_trust(&fingerprint).unwrap(), client.owner);
    // Revoking trust a second time is idempotent and keeps the device untrusted.
    assert_eq!(host.revoke_trust(&fingerprint).unwrap(), client.owner);
    assert_eq!(host.trusted_devices().len(), 1);
    assert!(!host.consume(&permit, client, request));
    assert!(host.reserve(&other_permit, other, Uuid::new_v4()));
    assert_eq!(
        host.enroll(stale_grant, |_| panic!("revoked grant re-enrolled"))
            .unwrap()
            .status,
        "Unavailable",
    );
    rejected(
        host.evaluate(&waiting, key.proof(&host, &waiting, client, None, true))
            .unwrap(),
        "ProofRejected",
    );
    drop(host);

    let reloaded = Authority::open(profile.path(), b"trust fixture").unwrap();
    assert_eq!(
        reloaded.trusted_devices(),
        [TrustedDevice {
            fingerprint: other_fingerprint,
            cert_fingerprint: hex::encode(other.owner),
            name: "Mac 客户端".into(),
        }]
    );
    let challenge = reloaded.begin(client, true).unwrap();
    rejected(
        reloaded
            .evaluate(
                &challenge,
                key.proof(&reloaded, &challenge, client, None, false),
            )
            .unwrap(),
        "PasswordRequired",
    );
    let mismatched = reloaded.begin(other, true).unwrap();
    rejected(
        reloaded
            .evaluate(
                &mismatched,
                key.proof(&reloaded, &mismatched, other, None, false),
            )
            .unwrap(),
        "ProofRejected",
    );
}

#[test]
fn revoke_all_drops_pending_grants_and_previously_trusted_keys_after_restart() {
    let profile = tempfile::tempdir().unwrap();
    let spki = b"bulk revocation host";
    let host = Authority::open(profile.path(), spki).unwrap();
    host.configure(true, Some("Fixture password")).unwrap();
    let client = channel(6, "127.0.0.1");
    let other = channel(7, "127.0.0.1");
    let key = Signer::new();
    let other_key = Signer::new();
    let request = |client, key: &Signer| {
        let challenge = host.begin(client, true).unwrap();
        let proof = key.proof(&host, &challenge, client, None, true);
        approval(host.evaluate(&challenge, proof).unwrap())
    };

    let allow = request(client, &key);
    let fingerprint = allow.fingerprint.clone();
    let grant = enrollment(host.decide(allow, Decision::Once).unwrap());
    let enrolled = host.enroll(grant, |_| Ok(())).unwrap();
    host.grant_trust(&fingerprint).unwrap();
    let permit = enrolled.launch_permit.unwrap();
    let lease = Uuid::new_v4();
    assert!(host.reserve(&permit, client, lease));
    let pending = request(other, &other_key);
    assert!(host.approval_pending(&pending));
    let trusted_challenge = host.begin(client, true).unwrap();
    let trusted_proof = key.proof(&host, &trusted_challenge, client, None, false);
    let old_grant = enrollment(host.evaluate(&trusted_challenge, trusted_proof).unwrap());

    host.revoke_all().unwrap();
    assert!(!host.approval_pending(&pending));
    assert!(!host.consume(&permit, client, lease));
    assert_eq!(
        host.enroll(old_grant, |_| panic!("revoked grant reached enrollment"))
            .unwrap()
            .status,
        "Unavailable"
    );
    drop(host);

    let host = Authority::open(profile.path(), spki).unwrap();
    assert!(host.enabled() && host.has_password());
    let challenge = host.begin(client, true).unwrap();
    let proof = key.proof(&host, &challenge, client, None, false);
    rejected(
        host.evaluate(&challenge, proof).unwrap(),
        "PasswordRequired",
    );
}

#[test]
fn proof_binds_nonce_host_certificate_key_and_direct_route() {
    let profile = tempfile::tempdir().unwrap();
    let host = Authority::open(profile.path(), b"verify host").unwrap();
    host.configure(true, None).unwrap();
    let client = channel(9, "192.168.0.2");
    let other = channel(10, "192.168.0.2");
    let signer = Signer::new();

    let earlier = host.begin(client, true).unwrap();
    let later = host.begin(client, true).unwrap();
    rejected(
        host.evaluate(&later, signer.proof(&host, &earlier, client, None, true))
            .unwrap(),
        "ProofRejected",
    );
    let challenge = host.begin(client, true).unwrap();
    rejected(
        host.evaluate(
            &challenge,
            signer.proof(&host, &challenge, other, None, true),
        )
        .unwrap(),
        "ProofRejected",
    );
    let challenge = host.begin(client, true).unwrap();
    let mut proof = signer.proof(&host, &challenge, client, None, true);
    proof.direct_address = false;
    rejected(host.evaluate(&challenge, proof).unwrap(), "InviteRequired");

    host.configure(true, Some("BindPass-1")).unwrap();
    let challenge = host.begin(client, true).unwrap();
    let req = approval(
        host.evaluate(
            &challenge,
            signer.proof(&host, &challenge, client, None, true),
        )
        .unwrap(),
    );
    let fingerprint = req.fingerprint.clone();
    let grant = enrollment(host.decide(req, Decision::Once).unwrap());
    host.enroll(grant, |_| Ok(())).unwrap();
    host.grant_trust(&fingerprint).unwrap();
    let changed = host.begin(other, true).unwrap();
    rejected(
        host.evaluate(&changed, signer.proof(&host, &changed, other, None, false))
            .unwrap(),
        "ProofRejected",
    );
    let other_signer = Signer::new();
    let changed = host.begin(client, true).unwrap();
    rejected(
        host.evaluate(
            &changed,
            other_signer.proof(&host, &changed, client, None, false),
        )
        .unwrap(),
        "ProofRejected",
    );
}

#[test]
fn rotation_and_disabled_state_invalidate_pending_work_and_throttle_passwords() {
    let profile = tempfile::tempdir().unwrap();
    let host = Authority::open(profile.path(), b"rotate host").unwrap();
    let client = channel(15, "192.168.0.5");
    let key = Signer::new();
    host.configure(true, Some("first-pass")).unwrap();
    let challenge = host.begin(client, true).unwrap();
    let request = approval(
        host.evaluate(&challenge, key.proof(&host, &challenge, client, None, true))
            .unwrap(),
    );
    host.configure(true, Some("second-pass")).unwrap();
    rejected(
        host.decide(request, Decision::Once).unwrap(),
        "ApprovalInterrupted",
    );

    let now = Instant::now();
    host.state
        .lock()
        .unwrap()
        .failed_passwords
        .extend([now; ATTEMPTS_PER_WINDOW]);
    let challenge = host.begin(client, false).unwrap();
    rejected(
        host.evaluate(
            &challenge,
            key.proof(&host, &challenge, client, Some("second-pass"), false),
        )
        .unwrap(),
        "RateLimited",
    );
    assert!(host.configure(false, None).is_err());
    assert!(host.enabled() && host.has_password());
    assert!(host.begin(client, true).is_some());
    host.clear_pending();
}

#[test]
fn failed_certificate_registration_never_returns_a_permit() {
    let profile = tempfile::tempdir().unwrap();
    let host = Authority::open(profile.path(), b"failed registration").unwrap();
    host.configure(true, None).unwrap();
    let client = channel(5, "127.0.0.1");
    let key = Signer::new();
    let challenge = host.begin(client, true).unwrap();
    let request = approval(
        host.evaluate(&challenge, key.proof(&host, &challenge, client, None, true))
            .unwrap(),
    );
    let grant = enrollment(host.decide(request, Decision::Once).unwrap());
    assert!(host
        .enroll(grant, |_| anyhow::bail!("fixture registration failed"))
        .is_err());
    let state = host.state.lock().unwrap();
    assert!(state.settings.devices.is_empty());
    assert!(state.permits.is_empty());
}

#[test]
fn local_invitation_is_reusable_but_each_guest_still_needs_authorization() {
    let profile = tempfile::tempdir().unwrap();
    let host = Authority::open(profile.path(), b"invitation host").unwrap();
    let client = channel(10, "127.0.0.1");
    let signer = Signer::new();
    assert!(host.enabled());
    assert!(host.mint_invitation("0.0.0.0".parse().unwrap()).is_err());
    let secret = host.mint_invitation(client.local.ip()).unwrap();
    assert!(host.invitation_active());

    let mut different = client;
    different.local = "127.0.0.2".parse().unwrap();
    let (challenge, proof) = invitation_proof(&host, &signer, different, &*secret, true);
    rejected(host.evaluate(&challenge, proof).unwrap(), "InviteRequired");
    different.route = ChannelRoute::Unavailable;
    assert!(host.begin(different, true).is_none());

    let (challenge, proof) = invitation_proof(&host, &signer, client, &[1; 31], true);
    rejected(host.evaluate(&challenge, proof).unwrap(), "InviteRequired");
    let mut wrong = *secret;
    wrong[0] ^= 1;
    let (challenge, proof) = invitation_proof(&host, &signer, client, &wrong, true);
    rejected(host.evaluate(&challenge, proof).unwrap(), "InviteRequired");
    let (challenge, proof) = invitation_proof(&host, &signer, client, &*secret, false);
    rejected(
        host.evaluate(&challenge, proof).unwrap(),
        "PasswordRequired",
    );

    let (challenge, proof) = invitation_proof(&host, &signer, client, &*secret, true);
    let request = approval(host.evaluate(&challenge, proof).unwrap());
    let grant = enrollment(host.decide(request, Decision::Once).unwrap());
    let first = host.enroll(grant, |_| Ok(())).unwrap();
    assert_eq!(first.method, Some("once"));

    let guest = channel(11, "127.0.0.1");
    let (challenge, proof) = invitation_proof(&host, &Signer::new(), guest, &*secret, true);
    let request = approval(host.evaluate(&challenge, proof).unwrap());
    let grant = enrollment(host.decide(request, Decision::Once).unwrap());
    assert_eq!(host.enroll(grant, |_| Ok(())).unwrap().method, Some("once"));

    host.close_invitation();
    assert!(!host.invitation_active());
    let permit = first.launch_permit.unwrap();
    let request = Uuid::new_v4();
    assert!(host.reserve(&permit, client, request));
    assert!(host.consume(&permit, client, request));
}

#[test]
fn expiration_rotation_and_revocation_block_pending_invite_enrollment() {
    let profile = tempfile::tempdir().unwrap();
    let host = Authority::open(profile.path(), b"rotating invitation host").unwrap();
    host.configure(true, None).unwrap();
    let client = channel(12, "127.0.0.1");
    let signer = Signer::new();
    let expired = host.mint_invitation(client.local.ip()).unwrap();
    host.state
        .lock()
        .unwrap()
        .invitation
        .as_mut()
        .unwrap()
        .expires = Instant::now();
    assert!(!host.invitation_active());
    let (challenge, proof) = invitation_proof(&host, &signer, client, &*expired, true);
    rejected(host.evaluate(&challenge, proof).unwrap(), "InviteRequired");

    let invitation = host.mint_invitation(client.local.ip()).unwrap();
    let (challenge, proof) = invitation_proof(&host, &signer, client, &*invitation, true);
    let request = approval(host.evaluate(&challenge, proof).unwrap());
    let replacement = host.mint_invitation(client.local.ip()).unwrap();
    rejected(
        host.decide(request, Decision::Once).unwrap(),
        "InviteRequired",
    );
    let (challenge, proof) = invitation_proof(&host, &signer, client, &*replacement, true);
    let request = approval(host.evaluate(&challenge, proof).unwrap());
    let grant = enrollment(host.decide(request, Decision::Once).unwrap());
    host.close_invitation();
    let reply = host
        .enroll(grant, |_| {
            panic!("revoked invitation registered a certificate")
        })
        .unwrap();
    assert_eq!(reply.status, "InviteRequired");
    assert!(reply.launch_permit.is_none());

    let _secret = host.mint_invitation(client.local.ip()).unwrap();
    assert!(
        !Authority::open(profile.path(), b"rotating invitation host")
            .unwrap()
            .invitation_active()
    );
    assert!(host.configure(false, None).is_err());
    assert!(host.invitation_active());
    host.configure(true, Some("New password 9")).unwrap();
    assert!(!host.invitation_active());
}

#[test]
fn tunnel_requires_its_own_invitation_and_never_prompts_the_lan_owner() {
    let profile = tempfile::tempdir().unwrap();
    let host = Authority::open(profile.path(), b"tunnel invitation Host").unwrap();
    host.configure(true, Some("TemporaryPass7")).unwrap();
    let lan = channel(13, "127.0.0.1");
    let tunnel = Channel {
        route: ChannelRoute::Tunnel,
        ..lan
    };
    let signer = Signer::new();
    assert!(host.begin(tunnel, true).is_none());
    let secret = host.mint_tunnel_invitation().unwrap();

    let ordinary = host.begin(tunnel, true).unwrap();
    let proof = signer.proof(&host, &ordinary, tunnel, Some("TemporaryPass7"), true);
    rejected(host.evaluate(&ordinary, proof).unwrap(), "InviteRequired");
    let (challenge, proof) = invitation_proof(&host, &signer, lan, &*secret, true);
    rejected(host.evaluate(&challenge, proof).unwrap(), "InviteRequired");
    let (challenge, proof) = invitation_proof(&host, &signer, tunnel, &*secret, true);
    let pending = approval(host.evaluate(&challenge, proof).unwrap());
    host.decide(pending, Decision::Deny).unwrap();

    assert!(host.renew_tunnel_invitation());
    let (challenge, mut proof) = invitation_proof(&host, &signer, tunnel, &*secret, true);
    proof.password = Some("TemporaryPass7".into());
    let grant = enrollment(host.evaluate(&challenge, proof).unwrap());
    let reply = host.enroll(grant, |_| Ok(())).unwrap();
    assert_eq!(reply.method, Some("password"));
    let permit = reply.launch_permit.unwrap();
    let request = Uuid::new_v4();
    assert!(!host.reserve(&permit, lan, request));
    assert!(host.reserve(&permit, tunnel, request));

    host.close_invitation();
    assert!(host.begin(tunnel, true).is_none());
    assert!(!host.renew_tunnel_invitation());
    assert!(!host.consume(&permit, tunnel, request));
    host.mint_tunnel_invitation().unwrap();
    assert!(!host.consume(&permit, tunnel, request));
    let now = Instant::now();
    host.state
        .lock()
        .unwrap()
        .invitation
        .as_mut()
        .unwrap()
        .expires = now;
    assert!(host.begin(tunnel, true).is_none());
    assert!(!host.renew_tunnel_invitation());
}

#[test]
fn password_rotation_preserves_verified_secret_across_staging_failures() {
    let profile = tempfile::tempdir().unwrap();
    let open = || Authority::open(profile.path(), b"rotation-fixture").unwrap();
    let host = open();
    host.configure(true, Some("FixtureOld-1")).unwrap();
    let staging = profile.path().join("device-access.secret.next");
    fs::create_dir(&staging).unwrap();
    assert!(host.configure(true, Some("FixtureNew-2")).is_err());
    assert_eq!(open().current_password().as_deref().map(String::as_str), Some("FixtureOld-1"));
    fs::remove_dir(&staging).unwrap();
    let primary = profile.path().join("device-access.secret");
    fs::remove_file(&primary).unwrap();
    fs::create_dir(&primary).unwrap();
    host.configure(true, Some("FixtureNew-2")).unwrap();
    assert!(host.verify_local_password("FixtureNew-2").is_ok());
    assert_eq!(open().current_password().as_deref().map(String::as_str), Some("FixtureNew-2"));
}

#[test]
fn current_password_local_verification_and_identity_rebind() {
    let profile = tempfile::tempdir().unwrap();
    let host = Authority::open(profile.path(), b"rebind host").unwrap();
    assert_eq!(host.current_password(), None);
    host.configure(true, None).unwrap();
    assert!(profile.path().join("device-access.json").is_file());

    host.configure(true, Some("UnifiedPass-1")).unwrap();
    assert_eq!(host.current_password().as_deref().map(String::as_str), Some("UnifiedPass-1"));
    assert!(host.verify_local_password("UnifiedPass-1").is_ok());
    assert!(host.verify_local_password("wrong-pass").is_err());

    let reopened = Authority::open(profile.path(), b"rebind host").unwrap();
    assert_eq!(reopened.current_password().as_deref().map(String::as_str), Some("UnifiedPass-1"));
    reopened.configure(true, Some("ResetWithoutOld-2")).unwrap();
    assert_eq!(
        reopened.current_password().as_deref().map(String::as_str),
        Some("ResetWithoutOld-2")
    );

    let first = channel(11, "127.0.0.1");
    let second = channel(12, "127.0.0.1");
    let signer = Signer::new();
    let challenge = reopened.begin(first, true).unwrap();
    let allow = approval(
        reopened
            .evaluate(
                &challenge,
                signer.proof(&reopened, &challenge, first, None, true),
            )
            .unwrap(),
    );
    let fingerprint = allow.fingerprint.clone();
    let grant = enrollment(reopened.decide(allow, Decision::Once).unwrap());
    assert_eq!(reopened.enroll(grant, |_| Ok(())).unwrap().method, Some("once"));
    reopened.grant_trust(&fingerprint).unwrap();

    // Same key with rotated TLS cert must reject passwordless connect, then rebind with password.
    let drift = reopened.begin(second, true).unwrap();
    rejected(
        reopened
            .evaluate(&drift, signer.proof(&reopened, &drift, second, None, false))
            .unwrap(),
        "ProofRejected",
    );
    let drift_pwd = reopened.begin(second, true).unwrap();
    let grant = enrollment(
        reopened
            .evaluate(
                &drift_pwd,
                signer.proof(
                    &reopened,
                    &drift_pwd,
                    second,
                    Some("ResetWithoutOld-2"),
                    false,
                ),
            )
            .unwrap(),
    );
    assert_eq!(
        reopened.enroll(grant, |_| Ok(())).unwrap().method,
        Some("password")
    );

    // New key claiming the bound certificate rejects password-only, then rebinds on owner approval.
    let replacement = Signer::new();
    let take_pwd = reopened.begin(second, true).unwrap();
    rejected(
        reopened
            .evaluate(
                &take_pwd,
                replacement.proof(
                    &reopened,
                    &take_pwd,
                    second,
                    Some("ResetWithoutOld-2"),
                    false,
                ),
            )
            .unwrap(),
        "ProofRejected",
    );
    let take_owner = reopened.begin(second, true).unwrap();
    let allow = approval(
        reopened
            .evaluate(
                &take_owner,
                replacement.proof(&reopened, &take_owner, second, None, true),
            )
            .unwrap(),
    );
    let grant = enrollment(reopened.decide(allow, Decision::Once).unwrap());
    assert_eq!(reopened.enroll(grant, |_| Ok(())).unwrap().method, Some("once"));
}
