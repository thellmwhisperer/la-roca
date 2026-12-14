#![allow(non_snake_case)]
use super::*;
use crate::{
    packages::contract::{build, data, install, packaged, tool},
    port_home::paths,
    port_lab::Lab,
};
const API: &str = "https://example.invalid";
const REPO: &str = "owner/sample";
fn archive(pkg: &Package) -> Vec<u8> {
    let out = Command::new("/usr/bin/tar")
        .env("COPYFILE_DISABLE", "1")
        .current_dir(&pkg.source)
        .args(["-czf", "../archive.tgz", SUMS])
        .args(pkg.files.keys())
        .output()
        .unwrap();
    assert!(out.status.success());
    fs::read(pkg.source.parent().unwrap().join("archive.tgz")).unwrap()
}
fn released(d: &Lab, v: &str) -> Package {
    let mut m = data(&["records"]);
    m["version"] = json!(v);
    let pkg = build(d, &m, &[("records.db", "published")]).unwrap();
    let bytes = archive(&pkg);
    let platform = update::platform(env::consts::OS, env::consts::ARCH).unwrap();
    let name = format!("sample-{v}-{platform}.tar.gz");
    let info = json!({"tag_name":v,"assets":[{"name":name,"url":format!("{API}/archive")},{"name":SUMS,"url":format!("{API}/sums")}]});
    let root = d.join(v);
    fs::create_dir(&root).unwrap();
    populate(
        &root,
        &paths(d),
        REPO,
        || {
            published(API, REPO, &root, Some(info), |asset| {
                if asset["name"] == name {
                    Ok(bytes.clone())
                } else {
                    Ok(format!("{:x}  {name}\n", Sha256::digest(&bytes)).into_bytes())
                }
            })
        },
        || panic!("unexpected tree checkout"),
    )
    .unwrap();
    let mut candidate = Package::inspect(root.to_str().unwrap(), &paths(d)).unwrap();
    candidate.receipt["source"] = json!(REPO);
    candidate
}
fn fallback(d: &Lab, release: Option<Value>, executable: bool) -> Result<()> {
    let dir = d.join("tree");
    populate(
        &dir,
        &paths(d),
        REPO,
        || {
            published(API, REPO, &dir, release, |_| {
                panic!("unexpected asset request")
            })
        },
        || {
            let pkg = if executable {
                build(d, &tool(), &[("roca-sample", "bin")])?
            } else {
                packaged(d)
            };
            fs::rename(pkg.source, &dir).map_err(err)
        },
    )
}
#[test]
fn TestResolveAcceptsPathsAndNormalizesRepositoryNames() {
    let d = Lab::new();
    let p = packaged(&d);
    assert_eq!(
        inspect(p.source.to_str().unwrap(), &paths(&d))
            .unwrap()
            .source,
        p.source
    );
    assert_eq!(
        remote_url(REPO, API).unwrap(),
        "https://github.com/owner/sample.git"
    );
    assert!(remote_url("owner/../bad", API).is_err());
}

#[test]
fn TestResolveAcceptsVerifiedReleaseArchivesFromDiskAndHTTP() {
    use std::net::TcpListener;
    let d = Lab::new();
    let name =
        "packages::source::contract::TestResolveAcceptsVerifiedReleaseArchivesFromDiskAndHTTP";
    if env::var("ROCA_TEST_HTTP_ARCHIVE").as_deref() != Ok(name) {
        let output = crate::update::https::command(&d, &env::current_exe().unwrap())
            .args(["--exact", name])
            .env("ROCA_TEST_HTTP_ARCHIVE", name)
            .env("HTTP_PROXY", "http://127.0.0.1:1")
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains(name),
            "{output:?}"
        );
        return;
    }
    let pkg = packaged(&d);
    let mut bytes = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast())
        .finish()
        .unwrap();
    bytes.extend(archive(&pkg));
    bytes.extend([0; 512]);
    let file = d.put("sample.tar.gz", &bytes);
    let disk = inspect(file.to_str().unwrap(), &paths(&d)).unwrap();
    assert_eq!(disk.files, pkg.files);
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://{}/sample.tgz", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let mut buf = [0; 4096];
        let n = s.read(&mut buf).unwrap();
        assert!(buf[..n].starts_with(b"GET /sample.tgz"));
        write!(
            s,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            bytes.len()
        )
        .unwrap();
        s.write_all(&bytes).unwrap()
    });
    let remote = inspect(&url, &paths(&d)).unwrap();
    server.join().unwrap();
    assert_eq!(remote.files, disk.files);
}

fn header(name: &str, kind: u8) -> [u8; 512] {
    let mut h = [0; 512];
    h[..name.len()].copy_from_slice(name.as_bytes());
    h[100..108].copy_from_slice(b"0000600\0");
    h[124..136].copy_from_slice(b"00000000000\0");
    h[156] = kind;
    h[148..156].fill(b' ');
    let sum = h.iter().map(|b| usize::from(*b)).sum::<usize>();
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    h
}
#[test]
fn TestResolveRefusesArchivePathsAndNonRegularEntries() {
    let d = Lab::new();
    let dir = d.join("dst");
    fs::create_dir(&dir).unwrap();
    for (name, kind) in [
        ("../outside", b'0'),
        ("sub/name", b'0'),
        ("link", b'2'),
        ("fifo", b'6'),
    ] {
        let entry = header(name, kind);
        assert!(unpack(&mut &entry[..], &dir).is_err());
    }
    assert!(!d.join("outside").exists());
    assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
}

#[test]
fn TestResolveRefusesArchiveWithTooManyEntries() {
    let d = Lab::new();
    let bytes = (0..1025)
        .flat_map(|n| header(&format!("entry{n}"), b'0'))
        .collect::<Vec<_>>();
    assert!(
        unpack(&mut &bytes[..], &d)
            .unwrap_err()
            .contains("more than 1024")
    );
}

#[test]
fn TestResolveRefusesANonHTTPSReleaseAPIForOwnerRepo() {
    assert!(
        remote_url(REPO, "http://example.invalid")
            .unwrap_err()
            .contains("https")
    );
}

#[test]
fn TestOwnerRepoInstallPrefersAPublishedReleaseArchive() {
    let d = Lab::new();
    let pkg = released(&d, "v1");
    let target = install(&d, &pkg, None);
    assert_eq!(fs::read(target.join("records.db")).unwrap(), b"published");
    assert_eq!(pkg.receipt["source"], REPO);
}

fn upgrade(d: &Lab, first: Package) {
    let target = install(d, &first, None);
    let db = target.join("records.db");
    fs::write(&db, "user rows").unwrap();
    let next = released(d, "v2");
    install(d, &next, Some(&first.receipt));
    let m = read_meta(&target, RECEIPT).unwrap();
    assert_eq!(m["version"], "v2");
    assert_eq!(m["source"], REPO);
    assert_eq!(fs::read(db).unwrap(), b"user rows");
}
#[test]
fn TestOwnerRepoUpdateMovesForwardAndPreservesCustodyBytes() {
    let d = Lab::new();
    upgrade(&d, released(&d, "v1"));
}

#[test]
fn TestUpdateRebasesASeedSourceOntoPublishedReleases() {
    let d = Lab::new();
    let seed = packaged(&d);
    assert_ne!(seed.receipt["source"], REPO);
    upgrade(&d, seed);
}

#[test]
fn TestReleaseLessDataOnlyOwnerRepoFallsBackToTheTree() {
    let d = Lab::new();
    fallback(&d, None, false).unwrap();
    assert!(d.join("tree/records.db").is_file());
}

#[test]
fn TestDataOnlyOwnerRepoFallsBackToTheTreeWhenTheReleaseCarriesNoPluginArchive() {
    let d = Lab::new();
    fallback(&d, Some(json!({"assets":[{"name":"readme.txt"}]})), false).unwrap();
    assert!(d.join("tree/plugin.json").is_file());
}

#[test]
fn TestOwnerRepoTreeFallbackRefusesAnExecutablePackage() {
    let d = Lab::new();
    assert!(fallback(&d, None, true).unwrap_err().contains("data-only"));
}
