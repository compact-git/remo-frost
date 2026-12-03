//! 自前の認証局(Remo CA)とサーバー証明書
use anyhow::{Context, Result};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, SanType,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use std::collections::BTreeSet;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use time::{Duration, OffsetDateTime};

pub struct Ca {
    pub cert_pem: String,
    pub cert_der: Vec<u8>,
    key_pem: String,
}

fn ca_paths(home: &Path) -> (PathBuf, PathBuf) {
    (home.join("remo-ca.pem"), home.join("remo-ca.key"))
}

fn write_private(path: &Path, body: &str) -> Result<()> {
    std::fs::write(path, body)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(windows)]
    crate::win::protect_file(path);
    Ok(())
}

impl Ca {
    /// 既存の CA を読み込む。無ければ新しく作る
    pub fn load_or_create(home: &Path) -> Result<Self> {
        let (cp, kp) = ca_paths(home);
        if cp.exists() && kp.exists() {
            let cert_pem = std::fs::read_to_string(&cp)?;
            let key_pem = std::fs::read_to_string(&kp)?;
            // 以前の版で作った鍵も、誰でも読める状態なら絞る
            #[cfg(windows)]
            crate::win::protect_file(&kp);
            let der = pem_to_der(&cert_pem).context("Remo CA の証明書を読めません")?;
            return Ok(Self { cert_pem, cert_der: der, key_pem });
        }
        std::fs::create_dir_all(home)?;
        let key = KeyPair::generate()?;
        let mut p = CertificateParams::new(Vec::<String>::new())?;
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, format!("Remo CA ({})", crate::sys::pc_name()));
        dn.push(DnType::OrganizationName, "Remo Frost");
        p.distinguished_name = dn;
        p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign, KeyUsagePurpose::DigitalSignature];
        let now = OffsetDateTime::now_utc();
        p.not_before = now - Duration::days(1);
        p.not_after = now + Duration::days(3650);
        let cert = p.self_signed(&key)?;
        let cert_pem = cert.pem();
        let key_pem = key.serialize_pem();
        std::fs::write(&cp, &cert_pem)?;
        write_private(&kp, &key_pem)?;
        tracing::info!("新しい Remo CA を作成しました: {}", cp.display());
        Ok(Self { cert_der: cert.der().to_vec(), cert_pem, key_pem })
    }

    /// サーバー証明書を発行する(名前と IP を入れる)
    pub fn issue(&self, dns: &[String], ips: &[IpAddr]) -> Result<(Vec<u8>, Vec<u8>)> {
        let ca_key = KeyPair::from_pem(&self.key_pem)?;
        let issuer = Issuer::from_ca_cert_pem(&self.cert_pem, ca_key)?;
        let key = KeyPair::generate()?;
        let mut p = CertificateParams::new(Vec::<String>::new())?;
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, dns.iter().find(|d| d.ends_with(".local")).cloned().unwrap_or_else(|| "remo-host".into()));
        p.distinguished_name = dn;
        let mut sans = vec![];
        for d in dns {
            sans.push(SanType::DnsName(d.clone().try_into()?));
        }
        for ip in ips {
            sans.push(SanType::IpAddress(*ip));
        }
        p.subject_alt_names = sans;
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        let now = OffsetDateTime::now_utc();
        p.not_before = now - Duration::days(1);
        p.not_after = now + Duration::days(397);
        let cert = p.signed_by(&key, &issuer)?;
        Ok((cert.der().to_vec(), key.serialize_der()))
    }

    /// iPhone / iPad / Mac 用の構成プロファイル
    pub fn mobileconfig(&self, name: &str) -> String {
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&self.cert_der);
        let uuid1 = pseudo_uuid(&self.cert_der, 1);
        let uuid2 = pseudo_uuid(&self.cert_der, 2);
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>PayloadContent</key><array><dict>
<key>PayloadCertificateFileName</key><string>remo-ca.cer</string>
<key>PayloadContent</key><data>{b64}</data>
<key>PayloadDisplayName</key><string>Remo CA ({name})</string>
<key>PayloadIdentifier</key><string>tokyo.rider.remo.ca.{uuid1}</string>
<key>PayloadType</key><string>com.apple.security.root</string>
<key>PayloadUUID</key><string>{uuid1}</string>
<key>PayloadVersion</key><integer>1</integer>
</dict></array>
<key>PayloadDisplayName</key><string>Remo Frost 証明書 ({name})</string>
<key>PayloadDescription</key><string>Remo Frost で {name} に安全に接続するための証明書です。</string>
<key>PayloadIdentifier</key><string>tokyo.rider.remo.profile.{uuid2}</string>
<key>PayloadType</key><string>Configuration</string>
<key>PayloadUUID</key><string>{uuid2}</string>
<key>PayloadVersion</key><integer>1</integer>
</dict></plist>
"#
        )
    }
}

fn pseudo_uuid(seed: &[u8], salt: u8) -> String {
    // 証明書ごとに一定の UUID 風文字列(暗号用途ではない)
    let mut h: [u8; 16] = [salt; 16];
    for (i, b) in seed.iter().enumerate() {
        h[i % 16] = h[i % 16].wrapping_mul(31).wrapping_add(*b);
    }
    let x: String = h.iter().map(|b| format!("{b:02X}")).collect();
    format!("{}-{}-{}-{}-{}", &x[0..8], &x[8..12], &x[12..16], &x[16..20], &x[20..32])
}

fn pem_to_der(pem: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    base64::engine::general_purpose::STANDARD.decode(body).ok()
}

/// TLS 接続ごとに今の証明書を返す。名前や IP が変わったら差し替える
#[derive(Debug)]
pub struct Resolver {
    current: RwLock<Arc<CertifiedKey>>,
    pub fingerprint: RwLock<String>,
}

impl ResolvesServerCert for Resolver {
    fn resolve(&self, _hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.current.read().unwrap().clone())
    }
}

/// 証明書に入れる名前と IP の組
pub fn identity(alias: &str) -> (Vec<String>, Vec<IpAddr>) {
    let mut names = BTreeSet::new();
    if !alias.is_empty() {
        names.insert(format!("{alias}.local"));
    }
    let pc = crate::sys::pc_name();
    names.insert(format!("{pc}.local"));
    names.insert(pc);
    names.insert("localhost".into());
    let mut ips = crate::sys::lan_ips();
    ips.push("127.0.0.1".parse().unwrap());
    (names.into_iter().collect(), ips)
}

fn certified(ca: &Ca, dns: &[String], ips: &[IpAddr]) -> Result<Arc<CertifiedKey>> {
    let (cert, key) = ca.issue(dns, ips)?;
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key));
    let signing = rustls::crypto::ring::sign::any_supported_type(&key)?;
    let chain = vec![CertificateDer::from(cert), CertificateDer::from(ca.cert_der.clone())];
    Ok(Arc::new(CertifiedKey::new(chain, signing)))
}

impl Resolver {
    pub fn new(ca: &Ca, alias: &str) -> Result<Arc<Self>> {
        let (dns, ips) = identity(alias);
        let ck = certified(ca, &dns, &ips)?;
        Ok(Arc::new(Self { current: RwLock::new(ck), fingerprint: RwLock::new(format!("{dns:?}{ips:?}")) }))
    }

    /// IP が変わっていたら発行し直す
    pub fn refresh(&self, ca: &Ca, alias: &str) {
        let (dns, ips) = identity(alias);
        let fp = format!("{dns:?}{ips:?}");
        if *self.fingerprint.read().unwrap() == fp {
            return;
        }
        match certified(ca, &dns, &ips) {
            Ok(ck) => {
                *self.current.write().unwrap() = ck;
                *self.fingerprint.write().unwrap() = fp;
                tracing::info!("IP の変化を検知したため、証明書を発行し直しました: {ips:?}");
            }
            Err(e) => tracing::warn!("証明書を発行し直せません: {e}"),
        }
    }
}
