use aether_crypto::{
    Error,
    pairing::{ClientOffer, HostOffer, destination},
    spectator::Issuer,
};
use proptest::prelude::*;

const CERT: [u8; 32] = [4; 32];
fn offer() -> Result<HostOffer, Error> {
    HostOffer::new(([192, 168, 1, 3], 4600).into(), CERT)
}

#[test]
fn refuse_public_addresses_wrong_pins_and_changed_qr() -> Result<(), Error> {
    assert!(HostOffer::new(([8, 8, 8, 8], 443).into(), CERT).is_err());
    let host = offer()?;
    assert_eq!(
        destination(host.qr())?,
        (([192, 168, 1, 3], 4600).into(), CERT)
    );
    assert!(ClientOffer::start(host.qr(), [5; 32]).is_err());
    for pos in [21, 22, 54, 86] {
        let host = offer()?;
        let mut qr = aether_crypto::LockedBytes::new(host.qr().len())?;
        qr.copy_from_slice(host.qr());
        qr[pos] ^= 1;
        let (_, observed_pin) = destination(&qr)?;
        let (client, hello) = ClientOffer::start(&qr, observed_pin)?;
        let (_, reply) = host.accept(&hello)?;
        assert!(client.finish(&reply).is_err());
    }
    Ok(())
}

#[test]
fn consume_wrong_confirmations() -> Result<(), Error> {
    let host = offer()?;
    let (client, hello) = ClientOffer::start(host.qr(), CERT)?;
    let (pending, reply) = host.accept(&hello)?;
    let (compare, mut proof) = client.finish(&reply)?;
    proof[31] ^= 1;
    assert!(pending.finish(&proof).is_err());
    assert!(compare.sas().iter().all(u8::is_ascii_hexdigit));
    assert!(compare.confirm(b"XXXXXX").is_err());
    Ok(())
}

#[test]
fn scope_binding_tamper_and_immediate_revocation() -> Result<(), Error> {
    let issuer = Issuer::new()?;
    let other = Issuer::new()?;
    let link = [9; 32];
    for pos in [0, 16, 32, 64, 127] {
        let inv = issuer.issue(&link)?;
        let mut token = *inv.token();
        token[pos] ^= 1;
        assert!(issuer.redeem(inv, &token, &link).is_err());
    }
    let inv = issuer.issue(&link)?;
    let token = *inv.token();
    assert!(issuer.redeem(inv, &token, &[7; 32]).is_err());
    let inv = issuer.issue(&link)?;
    let token = *inv.token();
    assert!(other.redeem(inv, &token, &link).is_err());
    let inv = issuer.issue(&link)?;
    let token = *inv.token();
    let (grant, handle) = issuer.redeem(inv, &token, &link)?;
    assert!(grant.is_active());
    drop(handle);
    assert!(!grant.is_active());
    Ok(())
}

proptest! {
    #[test]
    fn qr_parser_rejects_unframed(bytes in prop::collection::vec(any::<u8>(), 0..256)) {
        if bytes.len() != 102 || !bytes.starts_with(b"ADP\x01") {
            prop_assert!(destination(&bytes).is_err());
        }
    }
}
