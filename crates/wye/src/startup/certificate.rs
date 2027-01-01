//! The gateway's own certificate, and the private key that belongs to it.

use std::{path::Path, sync::Arc, time::Duration};

use gateway_core::config::Certificate;
use rustls::{
    CertificateError, Error, RootCertStore, ServerConfig,
    client::verify_server_cert_signed_by_trust_anchor,
    pki_types::{
        CertificateDer, PrivateKeyDer, UnixTime,
        pem::{self, PemObject},
    },
    server::ParsedCertificate,
};

use super::{StartupError, file_error, load_certificates};
use crate::tls::crypto_provider;

/// What HTTPS connections need, from the files that `certificate` names in
/// `config_dir`.
pub(crate) fn https(
    certificate: &Certificate,
    config_dir: &Path,
) -> Result<Arc<ServerConfig>, StartupError> {
    let chain = chain(certificate, config_dir)?;
    let path = config_dir.join(&certificate.key_file);
    let error = file_error("server.key_file", &path);
    let key = PrivateKeyDer::from_pem_file(&path).map_err(|e| {
        error(match e {
            pem::Error::NoItemsFound => "no private key found, or it needs a password".into(),
            e => e.to_string(),
        })
    })?;
    ServerConfig::builder_with_provider(Arc::new(crypto_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| StartupError::Tls(e.to_string()))?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map(Arc::new)
        .map_err(|e| match e {
            Error::InvalidCertificate(why) => unreadable(certificate, config_dir, &why),
            Error::InconsistentKeys(_) => {
                error("it isn't the key of the first certificate in cert_file".into())
            }
            Error::General(why) => error(why),
            e => error(e.to_string()),
        })
}

/// The certificate, and those that lead to its CA.
fn chain(
    certificate: &Certificate,
    config_dir: &Path,
) -> Result<Vec<CertificateDer<'static>>, StartupError> {
    load_certificates("server.cert_file", &config_dir.join(&certificate.cert_file))
}

fn unreadable(
    certificate: &Certificate,
    config_dir: &Path,
    why: &CertificateError,
) -> StartupError {
    let path = config_dir.join(&certificate.cert_file);
    file_error("server.cert_file", &path)(format!("the first certificate can't be read: {why}"))
}

/// When callers accept a certificate, and which of them.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Validity {
    /// Its first second, in Unix time.
    pub begins: u64,
    /// Its last second.
    pub ends: u64,
    /// Whether it leads to one of the CAs that callers were said to know.
    pub known: bool,
}

/// From when until when the certificate is good, and whether it is at `now`,
/// in Unix seconds, for a caller that knows the CAs in `roots`.
pub(crate) fn validity(
    certificate: &Certificate,
    config_dir: &Path,
    now: u64,
    roots: &RootCertStore,
) -> Result<Validity, StartupError> {
    let chain = chain(certificate, config_dir)?;
    let at = |time| verify(&chain, time, roots);
    // rustls tells the dates of a certificate only to those who come too early
    // or too late, and looks at them before anything else.
    let ends = match at(u64::MAX) {
        Err(CertificateError::ExpiredContext { not_after, .. }) => not_after.as_secs(),
        Err(why) => return Err(unreadable(certificate, config_dir, &why)),
        Ok(()) => u64::MAX,
    };
    let begins = match at(0) {
        Err(CertificateError::NotValidYetContext { not_before, .. }) => not_before.as_secs(),
        _ => 0,
    };
    Ok(Validity {
        begins,
        ends,
        known: at(now).is_ok(),
    })
}

/// Whether the first certificate of `chain` leads through the others to one of
/// `roots`, at `time` in Unix seconds.
fn verify(
    chain: &[CertificateDer<'_>],
    time: u64,
    roots: &RootCertStore,
) -> Result<(), CertificateError> {
    let (first, rest) = chain.split_first().ok_or(CertificateError::BadEncoding)?;
    let verified = ParsedCertificate::try_from(first).and_then(|first| {
        verify_server_cert_signed_by_trust_anchor(
            &first,
            roots,
            rest,
            UnixTime::since_unix_epoch(Duration::from_secs(time)),
            crypto_provider().signature_verification_algorithms.all,
        )
    });
    verified.map_err(|e| match e {
        Error::InvalidCertificate(why) => why,
        _ => CertificateError::BadEncoding,
    })
}

#[cfg(test)]
mod tests {
    use gateway_core::date::midnight;
    use wye_testkit::{TempDir, TestCa};

    use super::*;
    use crate::tls;

    fn files() -> Certificate {
        Certificate {
            cert_file: "cert.pem".into(),
            key_file: "key.pem".into(),
        }
    }

    /// The gateway starts, or why not, with these files in its folder.
    fn with(cert: &str, key: &str) -> Result<(), String> {
        let dir = TempDir::new("certificate");
        std::fs::write(dir.join("cert.pem"), cert).unwrap();
        std::fs::write(dir.join("key.pem"), key).unwrap();
        let shown = format!("{}/", dir.display());
        match https(&files(), &dir) {
            Ok(_) => Ok(()),
            Err(why) => Err(why.to_string().replace(&shown, "")),
        }
    }

    #[test]
    fn an_error_names_the_file_to_look_at_and_repeats_none_of_it() {
        let ca = TestCa::generate();
        let (cert, key) = ca.issue(2020..2040);
        let (_, other) = ca.issue(2020..2040);
        assert_eq!(with(&cert, &key), Ok(()));
        // As it is with the certificates that lead to a CA.
        assert_eq!(with(&format!("{cert}{}", ca.ca_pem()), &key), Ok(()));
        let fails = |cert: &str, key: &str, why: &str| {
            assert_eq!(with(cert, key), Err(why.to_owned()));
        };
        let not_its_key =
            "server.key_file key.pem: it isn't the key of the first certificate in cert_file";
        fails(&cert, &other, not_its_key);
        fails(&format!("{}{cert}", ca.ca_pem()), &key, not_its_key);
        fails(
            &cert,
            &cert,
            "server.key_file key.pem: no private key found, or it needs a password",
        );
        fails(
            &cert,
            &key.replace("PRIVATE KEY", "ENCRYPTED PRIVATE KEY"),
            "server.key_file key.pem: no private key found, or it needs a password",
        );
        fails(
            &key,
            &key,
            "server.cert_file cert.pem: no PEM certificates found",
        );
        fails(
            &key.replace("PRIVATE KEY", "CERTIFICATE"),
            &key,
            "server.cert_file cert.pem: the first certificate can't be read: BadEncoding",
        );
        let missing = https(&files(), Path::new("/surely/missing")).unwrap_err();
        assert_eq!(
            missing.to_string(),
            "server.cert_file /surely/missing/cert.pem: I/O error: No such file or directory \
             (os error 2)"
        );
    }

    #[test]
    fn a_certificate_has_two_dates_and_a_ca() {
        let ca = TestCa::generate();
        let dir = TempDir::new("validity");
        std::fs::write(dir.join("cert.pem"), ca.issue(2020..2040).0).unwrap();
        let day = |date| midnight(date).unwrap();
        let is = |known| Validity {
            begins: day("2020-01-01"),
            ends: day("2040-01-01"),
            known,
        };
        let validity = |now, roots: &[_]| {
            validity(&files(), &dir, day(now), &tls::roots(roots).unwrap()).unwrap()
        };
        assert_eq!(validity("2030-01-01", &[ca.ca_cert()]), is(true));
        assert_eq!(validity("2030-01-01", &[]), is(false));
        // The dates are the same from outside of them.
        assert_eq!(validity("2019-12-31", &[ca.ca_cert()]), is(false));
        assert_eq!(validity("2040-01-02", &[ca.ca_cert()]), is(false));
    }
}
