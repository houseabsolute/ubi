use crate::UbiBuilder;
use anyhow::{Context, Result};
use mockito::Server;
use platforms::PlatformReq;
use reqwest::header::ACCEPT;
use std::str::FromStr;
use test_log::test;
use url::Url;

#[test(tokio::test)]
// The `struct Test` in these tests is the first thing in the function body, but the
// `test(tokio::test)` attribute expands to statements before it, so clippy sees it as an item
// after a statement.
#[allow(clippy::items_after_statements)]
#[allow(clippy::too_many_lines)]
async fn asset_picking() -> Result<()> {
    struct Test {
        platforms: &'static [&'static str],
        expect_ubi: (u32, &'static str),
        // The error is matched as a prefix, since the full message lists every asset.
        expect_omegasort: Result<(u32, &'static str), &'static str>,
    }
    let tests: &[Test] = &[
        Test {
            platforms: &["aarch64-apple-darwin"],
            expect_ubi: (96_252_654, "ubi-Darwin-aarch64.tar.gz"),
            expect_omegasort: Ok((84_376_701, "omegasort_0.0.7_Darwin_arm64.tar.gz")),
        },
        Test {
            platforms: &["x86_64-apple-darwin"],
            expect_ubi: (96_252_671, "ubi-Darwin-x86_64.tar.gz"),
            expect_omegasort: Ok((84_376_694, "omegasort_0.0.7_Darwin_x86_64.tar.gz")),
        },
        Test {
            platforms: &["x86_64-unknown-freebsd"],
            expect_ubi: (1, "ubi-FreeBSD-x86_64.tar.gz"),
            expect_omegasort: Ok((84_376_692, "omegasort_0.0.7_FreeBSD_x86_64.tar.gz")),
        },
        Test {
            platforms: &["x86_64-unknown-illumos"],
            expect_ubi: (4, "ubi-Illumos-x86_64.tar.gz"),
            expect_omegasort: Ok((4, "omegasort_0.0.7_Illumos_x86_64.tar.gz")),
        },
        Test {
            platforms: &["aarch64-unknown-linux-gnu", "aarch64-unknown-linux-musl"],
            expect_ubi: (96_252_412, "ubi-Linux-aarch64-musl.tar.gz"),
            expect_omegasort: Ok((84_376_697, "omegasort_0.0.7_Linux_arm64.tar.gz")),
        },
        Test {
            platforms: &["arm-unknown-linux-musleabi"],
            expect_ubi: (96_252_419, "ubi-Linux-arm-musl.tar.gz"),
            expect_omegasort: Ok((42, "omegasort_0.0.7_Linux_arm.tar.gz")),
        },
        Test {
            platforms: &[
                "i586-unknown-linux-gnu",
                "i586-unknown-linux-musl",
                "i686-unknown-linux-gnu",
                "i686-unknown-linux-musl",
            ],
            expect_ubi: (62, "ubi-Linux-i586-musl.tar.gz"),
            expect_omegasort: Ok((62, "omegasort_0.0.7_Linux_386.tar.gz")),
        },
        Test {
            platforms: &["mips-unknown-linux-gnu", "mips-unknown-linux-musl"],
            expect_ubi: (50, "ubi-Linux-mips-musl.tar.gz"),
            expect_omegasort: Ok((50, "omegasort_0.0.7_Linux_mips.tar.gz")),
        },
        Test {
            platforms: &["mipsel-unknown-linux-gnu", "mipsel-unknown-linux-musl"],
            expect_ubi: (52, "ubi-Linux-mipsel-musl.tar.gz"),
            expect_omegasort: Ok((52, "omegasort_0.0.7_Linux_mipsle.tar.gz")),
        },
        Test {
            platforms: &[
                "mips64-unknown-linux-gnuabi64",
                "mips64-unknown-linux-muslabi64",
            ],
            expect_ubi: (51, "ubi-Linux-mips64-musl.tar.gz"),
            expect_omegasort: Ok((51, "omegasort_0.0.7_Linux_mips64.tar.gz")),
        },
        Test {
            platforms: &[
                "mips64el-unknown-linux-gnuabi64",
                "mips64el-unknown-linux-muslabi64",
            ],
            expect_ubi: (53, "ubi-Linux-mips64el-musl.tar.gz"),
            expect_omegasort: Ok((53, "omegasort_0.0.7_Linux_mips64le.tar.gz")),
        },
        Test {
            platforms: &["powerpc-unknown-linux-gnu"],
            expect_ubi: (54, "ubi-Linux-powerpc-gnu.tar.gz"),
            expect_omegasort: Ok((54, "omegasort_0.0.7_Linux_ppc.tar.gz")),
        },
        Test {
            platforms: &["powerpc64-unknown-linux-gnu"],
            expect_ubi: (55, "ubi-Linux-powerpc64-gnu.tar.gz"),
            expect_omegasort: Ok((55, "omegasort_0.0.7_Linux_ppc64.tar.gz")),
        },
        Test {
            platforms: &["powerpc64le-unknown-linux-gnu"],
            expect_ubi: (56, "ubi-Linux-powerpc64le-gnu.tar.gz"),
            expect_omegasort: Ok((56, "omegasort_0.0.7_Linux_ppc64le.tar.gz")),
        },
        Test {
            platforms: &["riscv64gc-unknown-linux-gnu"],
            expect_ubi: (57, "ubi-Linux-riscv64-gnu.tar.gz"),
            expect_omegasort: Ok((57, "omegasort_0.0.7_Linux_riscv64.tar.gz")),
        },
        Test {
            platforms: &["s390x-unknown-linux-gnu"],
            expect_ubi: (58, "ubi-Linux-s390x-gnu.tar.gz"),
            expect_omegasort: Ok((58, "omegasort_0.0.7_Linux_s390x.tar.gz")),
        },
        Test {
            platforms: &["sparc64-unknown-linux-gnu"],
            expect_ubi: (59, "ubi-Linux-sparc64-gnu.tar.gz"),
            expect_omegasort: Err(
                "could not find a release asset for this OS (linux) and architecture (sparc64) from",
            ),
        },
        Test {
            platforms: &["x86_64-unknown-linux-musl"],
            expect_ubi: (96_297_448, "ubi-Linux-x86_64-musl.tar.gz"),
            expect_omegasort: Ok((84_376_700, "omegasort_0.0.7_Linux_x86_64.tar.gz")),
        },
        Test {
            platforms: &["x86_64-unknown-netbsd"],
            expect_ubi: (5, "ubi-NetBSD-x86_64.tar.gz"),
            expect_omegasort: Ok((5, "omegasort_0.0.7_NetBSD_x86_64.tar.gz")),
        },
        Test {
            platforms: &["sparcv9-sun-solaris"],
            expect_ubi: (61, "ubi-Solaris-sparc64.tar.gz"),
            expect_omegasort: Err(
                "could not find a release asset for this OS (solaris) and architecture (sparc64) from",
            ),
        },
        Test {
            platforms: &["x86_64-pc-solaris"],
            expect_ubi: (6, "ubi-Solaris-x86_64.tar.gz"),
            expect_omegasort: Ok((6, "omegasort_0.0.7_Solaris_x86_64.tar.gz")),
        },
        Test {
            platforms: &["aarch64-pc-windows-msvc"],
            expect_ubi: (7, "ubi-Windows-aarch64.zip"),
            expect_omegasort: Ok((84_376_695, "omegasort_0.0.7_Windows_arm64.tar.gz")),
        },
        Test {
            platforms: &["x86_64-pc-windows-gnu", "x86_64-pc-windows-msvc"],
            expect_ubi: (96_252_617, "ubi-Windows-x86_64.zip"),
            expect_omegasort: Ok((84_376_693, "omegasort_0.0.7_Windows_x86_64.tar.gz")),
        },
    ];

    let mut server = Server::new_async().await;
    let url = server.url();
    let m1 = server
        .mock("GET", "/repos/houseabsolute/ubi/releases/latest")
        .match_header(ACCEPT.as_str(), "application/json")
        .with_status(reqwest::StatusCode::OK.as_u16() as usize)
        .with_body(UBI_LATEST_RESPONSE)
        .expect_at_least(tests.len())
        .create_async()
        .await;
    let m2 = server
        .mock("GET", "/repos/houseabsolute/omegasort/releases/latest")
        .match_header(ACCEPT.as_str(), "application/json")
        .with_status(reqwest::StatusCode::OK.as_u16() as usize)
        .with_body(OMEGASORT_LATEST_RESPONSE)
        .expect_at_least(tests.len())
        .create_async()
        .await;

    for t in tests {
        for p in t.platforms {
            let req = PlatformReq::from_str(p)
                .unwrap_or_else(|e| panic!("could not create PlatformReq for {p}: {e}"));
            let platform = req.matching_platforms().next().unwrap();

            let mut ubi = UbiBuilder::new()
                .project("houseabsolute/ubi")
                .platform(platform)
                .is_musl(false)
                .api_base_url(&url)
                .build()?;
            let asset = ubi
                .asset()
                .await
                .with_context(|| format!("picking a ubi asset for {p}"))?;
            let expect_ubi_url = Url::parse(&format!(
                "https://api.github.com/repos/houseabsolute/ubi/releases/assets/{}",
                t.expect_ubi.0
            ))?;
            assert_eq!(
                asset.url, expect_ubi_url,
                "picked {expect_ubi_url} as ubi url",
            );
            assert_eq!(
                asset.name, t.expect_ubi.1,
                "picked {} as ubi asset name",
                t.expect_ubi.1,
            );

            let mut ubi = UbiBuilder::new()
                .project("houseabsolute/omegasort")
                .platform(platform)
                .is_musl(false)
                .api_base_url(&url)
                .build()?;
            let res = ubi.asset().await;
            match t.expect_omegasort {
                Err(expect_err) => {
                    let err = match res {
                        Ok(asset) => panic!(
                            "expected an omegasort error for {p}, but it picked {}",
                            asset.name,
                        ),
                        Err(e) => e.to_string(),
                    };
                    assert!(
                        err.starts_with(expect_err),
                        "omegasort error for {p} was `{err}`, expected it to start with `{expect_err}`",
                    );
                }
                Ok(expect_omegasort) => {
                    let asset =
                        res.with_context(|| format!("picking an omegasort asset for {p}"))?;
                    let expect_omegasort_url = Url::parse(&format!(
                        "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/{}",
                        expect_omegasort.0
                    ))?;
                    assert_eq!(
                        asset.url, expect_omegasort_url,
                        "picked {expect_omegasort_url} as omegasort url",
                    );
                    assert_eq!(
                        asset.name, expect_omegasort.1,
                        "picked {} as omegasort ID",
                        expect_omegasort.1,
                    );
                }
            }
        }
    }

    m1.assert_async().await;
    m2.assert_async().await;

    Ok(())
}

// jq '[.assets[] | {"browser_download_url": .url} + {"name": .name}]' release.json
const UBI_LATEST_RESPONSE: &str = r#"
{
  "assets": [
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/96252654",
      "name": "ubi-Darwin-aarch64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/96252671",
      "name": "ubi-Darwin-x86_64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/1",
      "name": "ubi-FreeBSD-x86_64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/2",
      "name": "ubi-Fuchsia-aarch64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/3",
      "name": "ubi-Fuchsia-x86_64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/4",
      "name": "ubi-Illumos-x86_64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/96252412",
      "name": "ubi-Linux-aarch64-musl.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/96252419",
      "name": "ubi-Linux-arm-musl.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/62",
      "name": "ubi-Linux-i586-musl.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/50",
      "name": "ubi-Linux-mips-musl.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/52",
      "name": "ubi-Linux-mipsel-musl.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/51",
      "name": "ubi-Linux-mips64-musl.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/53",
      "name": "ubi-Linux-mips64el-musl.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/54",
      "name": "ubi-Linux-powerpc-gnu.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/55",
      "name": "ubi-Linux-powerpc64-gnu.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/56",
      "name": "ubi-Linux-powerpc64le-gnu.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/57",
      "name": "ubi-Linux-riscv64-gnu.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/58",
      "name": "ubi-Linux-s390x-gnu.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/59",
      "name": "ubi-Linux-sparc64-gnu.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/96297448",
      "name": "ubi-Linux-x86_64-musl.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/5",
      "name": "ubi-NetBSD-x86_64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/61",
      "name": "ubi-Solaris-sparc64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/6",
      "name": "ubi-Solaris-x86_64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/60",
      "name": "ubi-Solaris-sparcv9.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/7",
      "name": "ubi-Windows-aarch64.zip"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/ubi/releases/assets/96252617",
      "name": "ubi-Windows-x86_64.zip"
    }
  ],
  "published_at": "2024-01-01T00:00:00Z"
}
"#;

const OMEGASORT_LATEST_RESPONSE: &str = r#"
{
  "assets": [
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/84376696",
      "name": "checksums.txt"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/84376701",
      "name": "omegasort_0.0.7_Darwin_arm64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/84376694",
      "name": "omegasort_0.0.7_Darwin_x86_64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/84376698",
      "name": "omegasort_0.0.7_FreeBSD_arm64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/84376699",
      "name": "omegasort_0.0.7_FreeBSD_i386.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/84376692",
      "name": "omegasort_0.0.7_FreeBSD_x86_64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/2",
      "name": "omegasort_0.0.7_Fuchsia_arm64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/3",
      "name": "omegasort_0.0.7_Fuchsia_x86_64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/4",
      "name": "omegasort_0.0.7_Illumos_x86_64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/42",
      "name": "omegasort_0.0.7_Linux_arm.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/84376697",
      "name": "omegasort_0.0.7_Linux_arm64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/62",
      "name": "omegasort_0.0.7_Linux_386.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/50",
      "name": "omegasort_0.0.7_Linux_mips.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/52",
      "name": "omegasort_0.0.7_Linux_mipsle.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/51",
      "name": "omegasort_0.0.7_Linux_mips64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/53",
      "name": "omegasort_0.0.7_Linux_mips64le.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/54",
      "name": "omegasort_0.0.7_Linux_ppc.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/55",
      "name": "omegasort_0.0.7_Linux_ppc64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/56",
      "name": "omegasort_0.0.7_Linux_ppc64le.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/57",
      "name": "omegasort_0.0.7_Linux_riscv64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/58",
      "name": "omegasort_0.0.7_Linux_s390x.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/84376703",
      "name": "omegasort_0.0.7_Linux_i386.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/84376700",
      "name": "omegasort_0.0.7_Linux_x86_64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/5",
      "name": "omegasort_0.0.7_NetBSD_x86_64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/6",
      "name": "omegasort_0.0.7_Solaris_x86_64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/84376695",
      "name": "omegasort_0.0.7_Windows_arm64.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/84376702",
      "name": "omegasort_0.0.7_Windows_i386.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/houseabsolute/omegasort/releases/assets/84376693",
      "name": "omegasort_0.0.7_Windows_x86_64.tar.gz"
    }
  ],
  "published_at": "2024-01-01T00:00:00Z"
}
"#;

#[test(tokio::test)]
// The protobuf repo has some odd release naming. This tests that the
// matcher handles it.
// The `struct Test` in these tests is the first thing in the function body, but the
// `test(tokio::test)` attribute expands to statements before it, so clippy sees it as an item
// after a statement.
#[allow(clippy::items_after_statements)]
async fn matching_unusual_names() -> Result<()> {
    struct Test {
        platforms: &'static [&'static str],
        expect: &'static str,
    }
    let tests: &[Test] = &[
        Test {
            platforms: &["aarch64-apple-darwin"],
            expect: "protoc-22.2-osx-aarch_64.zip",
        },
        Test {
            platforms: &["x86_64-apple-darwin"],
            expect: "protoc-22.2-osx-x86_64.zip",
        },
        Test {
            platforms: &["aarch64-unknown-linux-gnu", "aarch64-unknown-linux-musl"],
            expect: "protoc-22.2-linux-aarch_64.zip",
        },
        Test {
            platforms: &[
                "i586-unknown-linux-gnu",
                "i586-unknown-linux-musl",
                "i686-unknown-linux-gnu",
                "i686-unknown-linux-musl",
            ],
            expect: "protoc-22.2-linux-x86_32.zip",
        },
        Test {
            platforms: &["powerpc64le-unknown-linux-gnu"],
            expect: "protoc-22.2-linux-ppcle_64.zip",
        },
        Test {
            platforms: &["s390x-unknown-linux-gnu"],
            expect: "protoc-22.2-linux-s390_64.zip",
        },
        Test {
            platforms: &["x86_64-unknown-linux-musl"],
            expect: "protoc-22.2-linux-x86_64.zip",
        },
        Test {
            platforms: &["x86_64-pc-windows-gnu", "x86_64-pc-windows-msvc"],
            expect: "protoc-22.2-win64.zip",
        },
        Test {
            platforms: &["i686-pc-windows-gnu", "i686-pc-windows-msvc"],
            expect: "protoc-22.2-win32.zip",
        },
    ];

    let mut server = Server::new_async().await;
    let url = server.url();
    let m1 = server
        .mock("GET", "/repos/protocolbuffers/protobuf/releases/latest")
        .match_header(ACCEPT.as_str(), "application/json")
        .with_status(reqwest::StatusCode::OK.as_u16() as usize)
        .with_body(PROTOBUF_LATEST_RESPONSE)
        .expect_at_least(tests.len())
        .create_async()
        .await;

    for t in tests {
        for p in t.platforms {
            let req = PlatformReq::from_str(p)
                .unwrap_or_else(|e| panic!("could not create PlatformReq for {p}: {e}"));
            let platform = req.matching_platforms().next().unwrap();
            let mut ubi = UbiBuilder::new()
                .project("protocolbuffers/protobuf")
                .platform(platform)
                .api_base_url(&url)
                .is_musl(p.contains("musl"))
                .build()?;
            let asset = ubi.asset().await?;
            assert_eq!(
                asset.name, t.expect,
                "picked {} as protobuf asset name",
                t.expect
            );
        }
    }

    m1.assert_async().await;

    Ok(())
}

const PROTOBUF_LATEST_RESPONSE: &str = r#"
{
  "assets": [
    {
      "browser_download_url": "https://api.github.com/repos/protocolbuffers/protobuf/releases/assets/98875803",
      "name": "protobuf-22.2.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/protocolbuffers/protobuf/releases/assets/98875802",
      "name": "protobuf-22.2.zip"
    },
    {
      "browser_download_url": "https://api.github.com/repos/protocolbuffers/protobuf/releases/assets/98875801",
      "name": "protoc-22.2-linux-aarch_64.zip"
    },
    {
      "browser_download_url": "https://api.github.com/repos/protocolbuffers/protobuf/releases/assets/98875800",
      "name": "protoc-22.2-linux-ppcle_64.zip"
    },
    {
      "browser_download_url": "https://api.github.com/repos/protocolbuffers/protobuf/releases/assets/98875799",
      "name": "protoc-22.2-linux-s390_64.zip"
    },
    {
      "browser_download_url": "https://api.github.com/repos/protocolbuffers/protobuf/releases/assets/98875810",
      "name": "protoc-22.2-linux-x86_32.zip"
    },
    {
      "browser_download_url": "https://api.github.com/repos/protocolbuffers/protobuf/releases/assets/98875811",
      "name": "protoc-22.2-linux-x86_64.zip"
    },
    {
      "browser_download_url": "https://api.github.com/repos/protocolbuffers/protobuf/releases/assets/98875812",
      "name": "protoc-22.2-osx-aarch_64.zip"
    },
    {
      "browser_download_url": "https://api.github.com/repos/protocolbuffers/protobuf/releases/assets/98875813",
      "name": "protoc-22.2-osx-universal_binary.zip"
    },
    {
      "browser_download_url": "https://api.github.com/repos/protocolbuffers/protobuf/releases/assets/98875814",
      "name": "protoc-22.2-osx-x86_64.zip"
    },
    {
      "browser_download_url": "https://api.github.com/repos/protocolbuffers/protobuf/releases/assets/98875815",
      "name": "protoc-22.2-win32.zip"
    },
    {
      "browser_download_url": "https://api.github.com/repos/protocolbuffers/protobuf/releases/assets/98875816",
      "name": "protoc-22.2-win64.zip"
    }
  ],
  "published_at": "2024-01-01T00:00:00Z"
}
"#;

// Reported in https://github.com/houseabsolute/ubi/issues/34
#[test(tokio::test)]
// The `struct Test` in these tests is the first thing in the function body, but the
// `test(tokio::test)` attribute expands to statements before it, so clippy sees it as an item
// after a statement.
#[allow(clippy::items_after_statements)]
async fn mkcert_matching() -> Result<()> {
    struct Test {
        platforms: &'static [&'static str],
        expect: &'static str,
    }
    let tests: &[Test] = &[
        Test {
            platforms: &["aarch64-apple-darwin"],
            expect: "mkcert-v1.4.4-darwin-arm64",
        },
        Test {
            platforms: &["x86_64-apple-darwin"],
            expect: "mkcert-v1.4.4-darwin-amd64",
        },
        Test {
            platforms: &["aarch64-unknown-linux-gnu", "aarch64-unknown-linux-musl"],
            expect: "mkcert-v1.4.4-linux-arm64",
        },
        Test {
            platforms: &["arm-unknown-linux-gnueabi", "arm-unknown-linux-musleabi"],
            expect: "mkcert-v1.4.4-linux-arm",
        },
        Test {
            platforms: &["x86_64-unknown-linux-musl"],
            expect: "mkcert-v1.4.4-linux-amd64",
        },
        Test {
            platforms: &["x86_64-pc-windows-gnu", "x86_64-pc-windows-msvc"],
            expect: "mkcert-v1.4.4-windows-amd64.exe",
        },
    ];

    let mut server = Server::new_async().await;
    let url = server.url();
    let m1 = server
        .mock("GET", "/repos/FiloSottile/mkcert/releases/latest")
        .match_header(ACCEPT.as_str(), "application/json")
        .with_status(reqwest::StatusCode::OK.as_u16() as usize)
        .with_body(MKCERT_LATEST_RESPONSE)
        .expect_at_least(tests.len())
        .create_async()
        .await;

    for t in tests {
        for p in t.platforms {
            let req = PlatformReq::from_str(p)
                .unwrap_or_else(|e| panic!("could not create PlatformReq for {p}: {e}"));
            let platform = req.matching_platforms().next().unwrap();
            let mut ubi = UbiBuilder::new()
                .project("FiloSottile/mkcert")
                .platform(platform)
                .api_base_url(&url)
                .build()?;
            let asset = ubi.asset().await?;
            assert_eq!(
                asset.name, t.expect,
                "picked {} as protobuf asset name",
                t.expect
            );
        }
    }

    m1.assert_async().await;

    Ok(())
}

const MKCERT_LATEST_RESPONSE: &str = r#"
{
  "assets": [
    {
      "browser_download_url": "https://api.github.com/repos/FiloSottile/mkcert/releases/assets/63709952",
      "name": "mkcert-v1.4.4-darwin-amd64"
    },
    {
      "browser_download_url": "https://api.github.com/repos/FiloSottile/mkcert/releases/assets/63709954",
      "name": "mkcert-v1.4.4-darwin-arm64"
    },
    {
      "browser_download_url": "https://api.github.com/repos/FiloSottile/mkcert/releases/assets/63709955",
      "name": "mkcert-v1.4.4-linux-amd64"
    },
    {
      "browser_download_url": "https://api.github.com/repos/FiloSottile/mkcert/releases/assets/63709956",
      "name": "mkcert-v1.4.4-linux-arm"
    },
    {
      "browser_download_url": "https://api.github.com/repos/FiloSottile/mkcert/releases/assets/63709957",
      "name": "mkcert-v1.4.4-linux-arm64"
    },
    {
      "browser_download_url": "https://api.github.com/repos/FiloSottile/mkcert/releases/assets/63709958",
      "name": "mkcert-v1.4.4-windows-amd64.exe"
    },
    {
      "browser_download_url": "https://api.github.com/repos/FiloSottile/mkcert/releases/assets/63709963",
      "name": "mkcert-v1.4.4-windows-arm64.exe"
    }
  ],
  "published_at": "2024-01-01T00:00:00Z"
}"#;

// Reported in https://github.com/houseabsolute/ubi/issues/34
#[test(tokio::test)]
// The `struct Test` in these tests is the first thing in the function body, but the
// `test(tokio::test)` attribute expands to statements before it, so clippy sees it as an item
// after a statement.
#[allow(clippy::items_after_statements)]
async fn jq_matching() -> Result<()> {
    struct Test {
        platforms: &'static [&'static str],
        expect: &'static str,
    }
    let tests: &[Test] = &[
        Test {
            platforms: &["x86_64-apple-darwin"],
            expect: "jq-osx-amd64",
        },
        Test {
            platforms: &["x86_64-unknown-linux-musl"],
            expect: "jq-linux64",
        },
        Test {
            platforms: &["i686-pc-windows-gnu", "i686-pc-windows-msvc"],
            expect: "jq-win32.exe",
        },
    ];

    let mut server = Server::new_async().await;
    let url = server.url();
    let m1 = server
        .mock("GET", "/repos/stedolan/jq/releases/latest")
        .match_header(ACCEPT.as_str(), "application/json")
        .with_status(reqwest::StatusCode::OK.as_u16() as usize)
        .with_body(JQ_LATEST_RESPONSE)
        .expect_at_least(tests.len())
        .create_async()
        .await;

    for t in tests {
        for p in t.platforms {
            let req = PlatformReq::from_str(p)
                .unwrap_or_else(|e| panic!("could not create PlatformReq for {p}: {e}"));
            let platform = req.matching_platforms().next().unwrap();
            let mut ubi = UbiBuilder::new()
                .project("stedolan/jq")
                .platform(platform)
                .api_base_url(&url)
                .build()?;
            let asset = ubi.asset().await?;
            assert_eq!(
                asset.name, t.expect,
                "picked {} as protobuf asset name",
                t.expect
            );
        }
    }

    m1.assert_async().await;

    Ok(())
}

const JQ_LATEST_RESPONSE: &str = r#"
{
  "assets": [
    {
      "browser_download_url": "https://api.github.com/repos/stedolan/jq/releases/assets/9780532",
      "name": "jq-1.6.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/stedolan/jq/releases/assets/9780533",
      "name": "jq-1.6.zip"
    },
    {
      "browser_download_url": "https://api.github.com/repos/stedolan/jq/releases/assets/9521004",
      "name": "jq-linux32"
    },
    {
      "browser_download_url": "https://api.github.com/repos/stedolan/jq/releases/assets/9521005",
      "name": "jq-linux64"
    },
    {
      "browser_download_url": "https://api.github.com/repos/stedolan/jq/releases/assets/9521006",
      "name": "jq-osx-amd64"
    },
    {
      "browser_download_url": "https://api.github.com/repos/stedolan/jq/releases/assets/9521007",
      "name": "jq-win32.exe"
    },
    {
      "browser_download_url": "https://api.github.com/repos/stedolan/jq/releases/assets/9521008",
      "name": "jq-win64.exe"
    }
  ],
  "published_at": "2024-01-01T00:00:00Z"
}"#;

#[test(tokio::test)]
async fn multiple_matches() -> Result<()> {
    let platforms = ["x86_64-pc-windows-gnu", "i686-pc-windows-gnu"];

    let mut server = Server::new_async().await;
    let url = server.url();
    let m1 = server
        .mock("GET", "/repos/test/multiple-matches/releases/latest")
        .match_header(ACCEPT.as_str(), "application/json")
        .with_status(reqwest::StatusCode::OK.as_u16() as usize)
        .with_body(MULTIPLE_MATCHES_RESPONSE)
        .expect_at_least(platforms.len())
        .create_async()
        .await;

    for p in platforms {
        let req = PlatformReq::from_str(p)
            .unwrap_or_else(|e| panic!("could not create PlatformReq for {p}: {e}"));
        let platform = req.matching_platforms().next().unwrap();
        let mut ubi = UbiBuilder::new()
            .project("test/multiple-matches")
            .platform(platform)
            .api_base_url(&url)
            .build()?;
        let asset = ubi.asset().await?;
        let expect = "mm-i686-pc-windows-gnu.zip";
        assert_eq!(asset.name, expect, "picked {expect} as protobuf asset name");
    }

    m1.assert_async().await;

    Ok(())
}

const MULTIPLE_MATCHES_RESPONSE: &str = r#"
{
  "assets": [
    {
      "browser_download_url": "https://api.github.com/repos/test/multiple-matches/releases/assets/9521007",
      "name": "mm-i686-pc-windows-gnu.zip"
    },
    {
      "browser_download_url": "https://api.github.com/repos/test/multiple-matches/releases/assets/9521008",
      "name": "mm-i686-pc-windows-msvc.zip"
    }
  ],
  "published_at": "2024-01-01T00:00:00Z"
}"#;

#[test(tokio::test)]
async fn macos_arm() -> Result<()> {
    let mut server = Server::new_async().await;
    let url = server.url();
    let m1 = server
        .mock("GET", "/repos/test/macos/releases/latest")
        .match_header(ACCEPT.as_str(), "application/json")
        .with_status(reqwest::StatusCode::OK.as_u16() as usize)
        .with_body(MACOS_RESPONSE1)
        .expect_at_least(1)
        .create_async()
        .await;

    let p = "aarch64-apple-darwin";
    let req = PlatformReq::from_str(p)
        .unwrap_or_else(|e| panic!("could not create PlatformReq for {p}: {e}"));
    let platform = req.matching_platforms().next().unwrap();
    let mut ubi = UbiBuilder::new()
        .project("test/macos")
        .platform(platform)
        .api_base_url(&url)
        .build()?;

    {
        let asset = ubi.asset().await?;
        let expect = "bat-v0.23.0-x86_64-apple-darwin.tar.gz";
        assert_eq!(
            asset.name, expect,
            "picked {expect} as macos bat asset name when only x86 binary is available"
        );
        m1.assert_async().await;
    }

    server.reset();

    let m2 = server
        .mock("GET", "/repos/test/macos/releases/latest")
        .match_header(ACCEPT.as_str(), "application/json")
        .with_status(reqwest::StatusCode::OK.as_u16() as usize)
        .with_body(MACOS_RESPONSE2)
        .expect_at_least(1)
        .create_async()
        .await;

    {
        let asset = ubi.asset().await?;
        let expect = "bat-v0.23.0-aarch64-apple-darwin.tar.gz";
        assert_eq!(
            asset.name, expect,
            "picked {expect} as macos bat asset name when ARM binary is available"
        );
        m2.assert_async().await;
    }

    Ok(())
}

const MACOS_RESPONSE1: &str = r#"
{
  "assets": [
    {
      "browser_download_url": "https://api.github.com/repos/sharkdp/bat/releases/assets/100890821",
      "name": "bat-v0.23.0-i686-unknown-linux-gnu.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/sharkdp/bat/releases/assets/100891186",
      "name": "bat-v0.23.0-x86_64-apple-darwin.tar.gz"
    }
  ],
  "published_at": "2024-01-01T00:00:00Z"
}"#;

const MACOS_RESPONSE2: &str = r#"
{
  "assets": [
    {
      "browser_download_url": "https://api.github.com/repos/sharkdp/bat/releases/assets/100890821",
      "name": "bat-v0.23.0-i686-unknown-linux-gnu.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/sharkdp/bat/releases/assets/100891186",
      "name": "bat-v0.23.0-x86_64-apple-darwin.tar.gz"
    },
    {
      "browser_download_url": "https://api.github.com/repos/sharkdp/bat/releases/assets/100891186",
      "name": "bat-v0.23.0-aarch64-apple-darwin.tar.gz"
    }
  ],
  "published_at": "2024-01-01T00:00:00Z"
}"#;

#[test(tokio::test)]
async fn os_without_arch() -> Result<()> {
    {
        let mut server = Server::new_async().await;
        let url = server.url();
        let m1 = server
            .mock("GET", "/repos/test/os-without-arch/releases/latest")
            .match_header(ACCEPT.as_str(), "application/json")
            .with_status(reqwest::StatusCode::OK.as_u16() as usize)
            .with_body(OS_WITHOUT_ARCH_RESPONSE1)
            .expect_at_least(1)
            .create_async()
            .await;

        let p = "x86_64-apple-darwin";
        let req = PlatformReq::from_str(p)
            .unwrap_or_else(|e| panic!("could not create PlatformReq for {p}: {e}"));
        let platform = req.matching_platforms().next().unwrap();
        let mut ubi = UbiBuilder::new()
            .project("test/os-without-arch")
            .platform(platform)
            .api_base_url(&url)
            .build()?;
        let asset = ubi.asset().await?;
        let expect = "gvproxy-darwin";
        assert_eq!(asset.name, expect, "picked {expect} as protobuf asset name");

        m1.assert_async().await;
    }

    {
        let mut server = Server::new_async().await;
        let url = server.url();
        let m1 = server
            .mock("GET", "/repos/test/os-without-arch/releases/latest")
            .match_header(ACCEPT.as_str(), "application/json")
            .with_status(reqwest::StatusCode::OK.as_u16() as usize)
            .with_body(OS_WITHOUT_ARCH_RESPONSE2)
            .expect_at_least(1)
            .create_async()
            .await;

        let p = "x86_64-apple-darwin";
        let req = PlatformReq::from_str(p)
            .unwrap_or_else(|e| panic!("could not create PlatformReq for {p}: {e}"));
        let platform = req.matching_platforms().next().unwrap();
        let mut ubi = UbiBuilder::new()
            .project("test/os-without-arch")
            .platform(platform)
            .api_base_url(&url)
            .build()?;
        let asset = ubi.asset().await;
        assert!(
            asset.is_err(),
            "should not have found an asset because the only darwin asset is for arm64",
        );

        m1.assert_async().await;
    }

    Ok(())
}

const OS_WITHOUT_ARCH_RESPONSE1: &str = r#"
{
  "assets": [
    {
      "browser_download_url": "https://api.github.com/repos/sharkdp/bat/releases/assets/100890821",
      "name": "gvproxy-darwin"
    },
    {
      "browser_download_url": "https://api.github.com/repos/sharkdp/bat/releases/assets/100891186",
      "name": "gvproxy-linux-amd64"
    },
    {
      "browser_download_url": "https://api.github.com/repos/sharkdp/bat/releases/assets/100891187",
      "name": "gvproxy-linux-arm64"
    }
  ],
  "published_at": "2024-01-01T00:00:00Z"
}"#;

const OS_WITHOUT_ARCH_RESPONSE2: &str = r#"
{
  "assets": [
    {
      "browser_download_url": "https://api.github.com/repos/sharkdp/bat/releases/assets/100890821",
      "name": "gvproxy-darwin-arm64"
    },
    {
      "browser_download_url": "https://api.github.com/repos/sharkdp/bat/releases/assets/100891186",
      "name": "gvproxy-linux-amd64"
    },
    {
      "browser_download_url": "https://api.github.com/repos/sharkdp/bat/releases/assets/100891187",
      "name": "gvproxy-linux-arm64"
    }
  ],
  "published_at": "2024-01-01T00:00:00Z"
}"#;

#[test]
fn min_age_days_validation() {
    // Test that setting min_age_days to 0 returns an error
    let result = UbiBuilder::new()
        .project("houseabsolute/ubi")
        .min_age_days(0)
        .build();

    assert!(result.is_err(), "min_age_days = 0 should return an error");
    let err = result.unwrap_err();
    assert!(
        err.to_string()
            .contains("min_age_days must be a positive number"),
        "error message should mention that min_age_days must be positive, got: {err}"
    );

    // Test that setting min_age_days to a positive number works
    let result = UbiBuilder::new()
        .project("houseabsolute/ubi")
        .min_age_days(7)
        .build();

    assert!(
        result.is_ok(),
        "min_age_days > 0 should succeed, got error: {:?}",
        result.unwrap_err()
    );
}

#[test(tokio::test)]
async fn min_age_days_picks_old_release() -> Result<()> {
    // Test that min_age_days filters releases correctly and picks an older release
    let mut server = Server::new_async().await;
    let url = server.url();

    // Create a mock response for /repos/test/project/releases (list endpoint)
    // with 3 releases at different ages
    let now = chrono::Utc::now();
    let two_days_ago = now - chrono::Duration::days(2);
    let ten_days_ago = now - chrono::Duration::days(10);
    let thirty_days_ago = now - chrono::Duration::days(30);

    let releases_response = format!(
        r#"[
  {{
    "assets": [
      {{
        "browser_download_url": "https://api.github.com/repos/test/project/releases/assets/1",
        "name": "project-Linux-x86_64-v1.0.0.tar.gz"
      }}
    ],
    "published_at": "{}"
  }},
  {{
    "assets": [
      {{
        "browser_download_url": "https://api.github.com/repos/test/project/releases/assets/2",
        "name": "project-Linux-x86_64-v0.9.0.tar.gz"
      }}
    ],
    "published_at": "{}"
  }},
  {{
    "assets": [
      {{
        "browser_download_url": "https://api.github.com/repos/test/project/releases/assets/3",
        "name": "project-Linux-x86_64-v0.8.0.tar.gz"
      }}
    ],
    "published_at": "{}"
  }}
]"#,
        two_days_ago.to_rfc3339(),
        ten_days_ago.to_rfc3339(),
        thirty_days_ago.to_rfc3339()
    );

    let m = server
        .mock("GET", "/repos/test/project/releases")
        // We ask for the biggest page the forge allows, so we need fewer requests.
        .match_query(mockito::Matcher::UrlEncoded(
            "per_page".into(),
            "100".into(),
        ))
        .match_header(ACCEPT.as_str(), "application/json")
        .with_status(reqwest::StatusCode::OK.as_u16() as usize)
        .with_body(releases_response)
        .expect(1)
        .create_async()
        .await;

    let p = "x86_64-unknown-linux-musl";
    let req = PlatformReq::from_str(p)
        .unwrap_or_else(|e| panic!("could not create PlatformReq for {p}: {e}"));
    let platform = req.matching_platforms().next().unwrap();

    // Request with min_age_days = 7 should pick the 10-day-old release
    let mut ubi = UbiBuilder::new()
        .project("test/project")
        .platform(platform)
        .api_base_url(&url)
        .min_age_days(7)
        .build()?;

    let asset = ubi.asset().await?;
    assert_eq!(
        asset.name, "project-Linux-x86_64-v0.9.0.tar.gz",
        "should pick the 10-day-old release (first one older than 7 days)"
    );

    m.assert_async().await;

    Ok(())
}

#[test(tokio::test)]
async fn min_age_days_too_large_is_an_error() -> Result<()> {
    // The cutoff date is computed before any request is made, so the server needs no mocks.
    let server = Server::new_async().await;
    let url = server.url();

    let mut ubi = UbiBuilder::new()
        .project("test/project")
        .platform(platforms::Platform::find("x86_64-unknown-linux-musl").unwrap())
        .api_base_url(&url)
        .min_age_days(u32::MAX)
        .build()?;

    match ubi.asset().await {
        Ok(_) => panic!("expected an error for a huge min_age_days"),
        Err(e) => assert!(
            e.to_string()
                .contains(&format!("{} days is too far in the past", u32::MAX)),
            "got error: {e}"
        ),
    }

    Ok(())
}

#[test(tokio::test)]
async fn min_age_days_no_old_enough_release() -> Result<()> {
    // Test that min_age_days returns an error when no releases are old enough
    let mut server = Server::new_async().await;
    let url = server.url();

    let now = chrono::Utc::now();
    let two_days_ago = now - chrono::Duration::days(2);
    let five_days_ago = now - chrono::Duration::days(5);

    let releases_response = format!(
        r#"[
  {{
    "assets": [
      {{
        "browser_download_url": "https://api.github.com/repos/test/project/releases/assets/1",
        "name": "project-Linux-x86_64-v1.0.0.tar.gz"
      }}
    ],
    "published_at": "{}"
  }},
  {{
    "assets": [
      {{
        "browser_download_url": "https://api.github.com/repos/test/project/releases/assets/2",
        "name": "project-Linux-x86_64-v0.9.0.tar.gz"
      }}
    ],
    "published_at": "{}"
  }}
]"#,
        two_days_ago.to_rfc3339(),
        five_days_ago.to_rfc3339()
    );

    let m = server
        .mock("GET", "/repos/test/project/releases")
        .match_query(mockito::Matcher::Any)
        .match_header(ACCEPT.as_str(), "application/json")
        .with_status(reqwest::StatusCode::OK.as_u16() as usize)
        .with_body(releases_response)
        .expect(1)
        .create_async()
        .await;

    let p = "x86_64-unknown-linux-musl";
    let req = PlatformReq::from_str(p)
        .unwrap_or_else(|e| panic!("could not create PlatformReq for {p}: {e}"));
    let platform = req.matching_platforms().next().unwrap();

    // Request with min_age_days = 10 should fail since no release is that old
    let mut ubi = UbiBuilder::new()
        .project("test/project")
        .platform(platform)
        .api_base_url(&url)
        .min_age_days(10)
        .build()?;

    let result = ubi.asset().await;
    assert!(
        result.is_err(),
        "should return an error when no releases are old enough"
    );

    let err = result.unwrap_err();
    assert!(
        err.to_string()
            .contains("No releases found older than 10 days after looking at 1 page of releases"),
        "error message should mention no releases found, got: {err}"
    );

    m.assert_async().await;

    Ok(())
}

#[test(tokio::test)]
async fn min_age_days_picks_release_just_past_threshold() -> Result<()> {
    // The release is dated 7 days before the clock reading here, and the cutoff comes from a later
    // reading, so the release is always a little older than the cutoff. The test for a release
    // exactly at the cutoff is in forge.rs, where the cutoff can be fixed.
    let mut server = Server::new_async().await;
    let url = server.url();

    let now = chrono::Utc::now();
    let seven_days_ago = now - chrono::Duration::days(7);
    let six_days_ago = now - chrono::Duration::days(6);

    let releases_response = format!(
        r#"[
  {{
    "assets": [
      {{
        "browser_download_url": "https://api.github.com/repos/test/project/releases/assets/1",
        "name": "project-Linux-x86_64-v1.0.0.tar.gz"
      }}
    ],
    "published_at": "{}"
  }},
  {{
    "assets": [
      {{
        "browser_download_url": "https://api.github.com/repos/test/project/releases/assets/2",
        "name": "project-Linux-x86_64-v0.9.0.tar.gz"
      }}
    ],
    "published_at": "{}"
  }}
]"#,
        six_days_ago.to_rfc3339(),
        seven_days_ago.to_rfc3339()
    );

    let m = server
        .mock("GET", "/repos/test/project/releases")
        .match_query(mockito::Matcher::Any)
        .match_header(ACCEPT.as_str(), "application/json")
        .with_status(reqwest::StatusCode::OK.as_u16() as usize)
        .with_body(releases_response)
        .expect(1)
        .create_async()
        .await;

    let p = "x86_64-unknown-linux-musl";
    let req = PlatformReq::from_str(p)
        .unwrap_or_else(|e| panic!("could not create PlatformReq for {p}: {e}"));
    let platform = req.matching_platforms().next().unwrap();

    // Request with min_age_days = 7 should pick the 7-day-old release
    let mut ubi = UbiBuilder::new()
        .project("test/project")
        .platform(platform)
        .api_base_url(&url)
        .min_age_days(7)
        .build()?;

    let asset = ubi.asset().await?;
    assert_eq!(
        asset.name, "project-Linux-x86_64-v0.9.0.tar.gz",
        "should pick the release that is 7 days old"
    );

    m.assert_async().await;

    Ok(())
}

#[test(tokio::test)]
async fn min_age_days_skips_prereleases() -> Result<()> {
    // Without min_age_days, ubi asks for /releases/latest, which never returns a prerelease. The
    // release list includes prereleases, so the min_age_days path has to skip them itself.
    let mut server = Server::new_async().await;
    let url = server.url();

    let now = chrono::Utc::now();
    let ten_days_ago = now - chrono::Duration::days(10);
    let forty_days_ago = now - chrono::Duration::days(40);

    let releases_response = format!(
        r#"[
  {{
    "assets": [
      {{
        "browser_download_url": "https://api.github.com/repos/test/project/releases/assets/2",
        "name": "project-Linux-x86_64-v2.0.0-rc1.tar.gz"
      }}
    ],
    "prerelease": true,
    "published_at": "{}"
  }},
  {{
    "assets": [
      {{
        "browser_download_url": "https://api.github.com/repos/test/project/releases/assets/1",
        "name": "project-Linux-x86_64-v1.0.0.tar.gz"
      }}
    ],
    "prerelease": false,
    "published_at": "{}"
  }}
]"#,
        ten_days_ago.to_rfc3339(),
        forty_days_ago.to_rfc3339()
    );

    let m = server
        .mock("GET", "/repos/test/project/releases")
        .match_query(mockito::Matcher::Any)
        .match_header(ACCEPT.as_str(), "application/json")
        .with_status(reqwest::StatusCode::OK.as_u16() as usize)
        .with_body(releases_response)
        .expect(1)
        .create_async()
        .await;

    let p = "x86_64-unknown-linux-musl";
    let req = PlatformReq::from_str(p)
        .unwrap_or_else(|e| panic!("could not create PlatformReq for {p}: {e}"));
    let platform = req.matching_platforms().next().unwrap();

    let mut ubi = UbiBuilder::new()
        .project("test/project")
        .platform(platform)
        .api_base_url(&url)
        .min_age_days(7)
        .build()?;

    let asset = ubi.asset().await?;
    assert_eq!(
        asset.name, "project-Linux-x86_64-v1.0.0.tar.gz",
        "should skip the prerelease and pick the stable release"
    );

    m.assert_async().await;

    Ok(())
}

#[test(tokio::test)]
async fn min_age_days_follows_pagination() -> Result<()> {
    // The release list is paginated. When every release on the first page is too new, ubi has to
    // follow the `Link` header to the next page to find one that is old enough.
    let mut server = Server::new_async().await;
    let url = server.url();

    let now = chrono::Utc::now();
    let one_day_ago = now - chrono::Duration::days(1);
    let sixty_days_ago = now - chrono::Duration::days(60);

    let page_1: Vec<_> = (0..30)
        .map(|i| {
            serde_json::json!({
                "assets": [{
                    "browser_download_url": format!("https://api.github.com/repos/test/project/releases/assets/{i}"),
                    "name": format!("project-Linux-x86_64-v2.0.{i}.tar.gz"),
                }],
                "published_at": one_day_ago.to_rfc3339(),
            })
        })
        .collect();
    let page_2 = serde_json::json!([{
        "assets": [{
            "browser_download_url": "https://api.github.com/repos/test/project/releases/assets/100",
            "name": "project-Linux-x86_64-v1.0.0.tar.gz",
        }],
        "published_at": sixty_days_ago.to_rfc3339(),
    }]);

    // The next page lives at a path of its own, so the test does not depend on how ubi builds the
    // query string for the first request. A real forge puts a query string in this URL, and ubi
    // should follow whatever URL it is given.
    let m1 = server
        .mock("GET", "/repos/test/project/releases")
        .match_query(mockito::Matcher::Any)
        .match_header(ACCEPT.as_str(), "application/json")
        .with_status(reqwest::StatusCode::OK.as_u16() as usize)
        .with_header(
            "link",
            &format!(r#"<{url}/next-page>; rel="next", <{url}/next-page>; rel="last""#),
        )
        .with_body(serde_json::to_string(&page_1)?)
        .expect(1)
        .create_async()
        .await;
    let m2 = server
        .mock("GET", "/next-page")
        .match_header(ACCEPT.as_str(), "application/json")
        .with_status(reqwest::StatusCode::OK.as_u16() as usize)
        .with_body(page_2.to_string())
        .expect(1)
        .create_async()
        .await;

    let p = "x86_64-unknown-linux-musl";
    let req = PlatformReq::from_str(p)
        .unwrap_or_else(|e| panic!("could not create PlatformReq for {p}: {e}"));
    let platform = req.matching_platforms().next().unwrap();

    let mut ubi = UbiBuilder::new()
        .project("test/project")
        .platform(platform)
        .api_base_url(&url)
        .min_age_days(7)
        .build()?;

    let asset = ubi.asset().await?;
    assert_eq!(
        asset.name, "project-Linux-x86_64-v1.0.0.tar.gz",
        "should pick the old enough release from the second page"
    );

    m1.assert_async().await;
    m2.assert_async().await;

    Ok(())
}

#[test(tokio::test)]
async fn min_age_days_does_not_follow_next_link_to_another_origin() -> Result<()> {
    // Every API request carries the token, so following a `next` link to another host would send
    // the token there.
    let mut server = Server::new_async().await;
    let mut other_server = Server::new_async().await;
    let other_url = other_server.url();

    let m1 = mock_new_releases_page(&mut server, &format!("{other_url}/next-page")).await?;
    let m2 = other_server
        .mock("GET", mockito::Matcher::Any)
        .expect(0)
        .create_async()
        .await;

    let err = min_age_ubi(&server.url())?.asset().await.unwrap_err();
    assert!(
        err.to_string()
            .contains("No releases found older than 7 days after looking at 1 page of releases"),
        "got: {err}"
    );

    m1.assert_async().await;
    m2.assert_async().await;

    Ok(())
}

#[test(tokio::test)]
async fn min_age_days_stops_after_max_pages() -> Result<()> {
    // A forge that always returns a `next` link must not send ubi into an endless loop.
    let mut server = Server::new_async().await;
    let url = server.url();

    let m = mock_new_releases_page(&mut server, &format!("{url}/repos/test/project/releases"))
        .await?
        .expect(10);

    let err = min_age_ubi(&url)?.asset().await.unwrap_err();
    assert!(
        err.to_string()
            .contains("No releases found older than 7 days after looking at 10 pages of releases"),
        "got: {err}"
    );

    m.assert_async().await;

    Ok(())
}

#[test(tokio::test)]
async fn min_age_days_skips_drafts() -> Result<()> {
    // GitHub lists draft releases when the token has push access. A draft is not a real release,
    // so ubi must skip it. GitHub sends no publish date for a draft, which would skip it anyway, but
    // Forgejo can send one. This draft has an old date so that only the draft check skips it.
    let mut server = Server::new_async().await;

    let sixty_days_ago = (chrono::Utc::now() - chrono::Duration::days(60)).to_rfc3339();
    let body = serde_json::json!([
        {
            "assets": [{
                "browser_download_url": "https://api.github.com/repos/test/project/releases/assets/1",
                "name": "project-Linux-x86_64-v2.0.0.tar.gz",
            }],
            "draft": true,
            "published_at": sixty_days_ago,
        },
        {
            "assets": [{
                "browser_download_url": "https://api.github.com/repos/test/project/releases/assets/2",
                "name": "project-Linux-x86_64-v1.0.0.tar.gz",
            }],
            "draft": false,
            "published_at": sixty_days_ago,
        },
    ]);
    let m = server
        .mock("GET", "/repos/test/project/releases")
        .match_query(mockito::Matcher::Any)
        .with_status(reqwest::StatusCode::OK.as_u16() as usize)
        .with_body(body.to_string())
        .expect(1)
        .create_async()
        .await;

    let asset = min_age_ubi(&server.url())?.asset().await?;
    assert_eq!(asset.name, "project-Linux-x86_64-v1.0.0.tar.gz");

    m.assert_async().await;

    Ok(())
}

#[test(tokio::test)]
async fn min_age_days_skips_releases_with_no_date() -> Result<()> {
    // Without a date we can't tell how old a release is, so ubi must skip it rather than fail or
    // treat it as old enough.
    let mut server = Server::new_async().await;

    let body = serde_json::json!([
        {
            "assets": [{
                "browser_download_url": "https://api.github.com/repos/test/project/releases/assets/1",
                "name": "project-Linux-x86_64-v2.0.0.tar.gz",
            }],
            "draft": false,
            "published_at": null,
        },
        {
            "assets": [{
                "browser_download_url": "https://api.github.com/repos/test/project/releases/assets/2",
                "name": "project-Linux-x86_64-v1.0.0.tar.gz",
            }],
            "draft": false,
            "published_at": (chrono::Utc::now() - chrono::Duration::days(60)).to_rfc3339(),
        },
    ]);
    let m = server
        .mock("GET", "/repos/test/project/releases")
        .match_query(mockito::Matcher::Any)
        .with_status(reqwest::StatusCode::OK.as_u16() as usize)
        .with_body(body.to_string())
        .expect(1)
        .create_async()
        .await;

    let asset = min_age_ubi(&server.url())?.asset().await?;
    assert_eq!(asset.name, "project-Linux-x86_64-v1.0.0.tar.gz");

    m.assert_async().await;

    Ok(())
}

#[test(tokio::test)]
async fn min_age_days_uses_gitlab_created_at_when_later() -> Result<()> {
    // Whoever creates a GitLab release can set `released_at` to any date, so a new release could be
    // backdated to pass the age check. The server sets `created_at` itself, so ubi must use the
    // later of the two dates.
    let mut server = Server::new_async().await;

    let now = chrono::Utc::now();
    let sixty_days_ago = (now - chrono::Duration::days(60)).to_rfc3339();
    let body = serde_json::json!([
        {
            "assets": { "links": [{
                "name": "project-Linux-x86_64-v2.0.0.tar.gz",
                "url": "https://gitlab.com/test/project/-/releases/v2.0.0/downloads/2",
            }]},
            "created_at": now.to_rfc3339(),
            "released_at": sixty_days_ago,
        },
        {
            "assets": { "links": [{
                "name": "project-Linux-x86_64-v1.0.0.tar.gz",
                "url": "https://gitlab.com/test/project/-/releases/v1.0.0/downloads/1",
            }]},
            "created_at": sixty_days_ago,
            "released_at": sixty_days_ago,
        },
    ]);
    let url = server.url();
    let m = server
        .mock("GET", "/projects/test%2Fproject/releases")
        .match_query(mockito::Matcher::Any)
        .with_status(reqwest::StatusCode::OK.as_u16() as usize)
        .with_body(body.to_string())
        .expect(1)
        .create_async()
        .await;

    let mut ubi = UbiBuilder::new()
        .project("test/project")
        .forge(crate::ForgeType::GitLab)
        .platform(platforms::Platform::find("x86_64-unknown-linux-musl").unwrap())
        .api_base_url(&url)
        .min_age_days(7)
        .build()?;
    let asset = ubi.asset().await?;
    assert_eq!(
        asset.name, "project-Linux-x86_64-v1.0.0.tar.gz",
        "should skip the release that was created today with an old released_at"
    );

    m.assert_async().await;

    Ok(())
}

// On GitHub, a release's `created_at` is the date of the tagged commit, which the committer
// controls, so it can be in the future. Newer Gitea versions do the same. Only GitLab's
// `released_at` can be backdated, so only GitLab uses `created_at` for the age check.
#[rstest::rstest]
#[case::github(crate::ForgeType::GitHub)]
#[case::forgejo(crate::ForgeType::Forgejo)]
#[test_log::test(tokio::test)]
async fn min_age_days_ignores_created_at_outside_gitlab(
    #[case] forge: crate::ForgeType,
) -> Result<()> {
    let mut server = Server::new_async().await;

    let now = chrono::Utc::now();
    let body = serde_json::json!([
        {
            "assets": [{
                "browser_download_url": "https://example.com/assets/2",
                "name": "project-Linux-x86_64-v2.0.0.tar.gz",
            }],
            "created_at": (now + chrono::Duration::days(365)).to_rfc3339(),
            "published_at": (now - chrono::Duration::days(30)).to_rfc3339(),
        },
        {
            "assets": [{
                "browser_download_url": "https://example.com/assets/1",
                "name": "project-Linux-x86_64-v1.0.0.tar.gz",
            }],
            "published_at": (now - chrono::Duration::days(60)).to_rfc3339(),
        },
    ]);
    let m = server
        .mock("GET", "/repos/test/project/releases")
        .match_query(mockito::Matcher::Any)
        .with_status(reqwest::StatusCode::OK.as_u16() as usize)
        .with_body(body.to_string())
        .expect(1)
        .create_async()
        .await;

    let url = server.url();
    let mut ubi = UbiBuilder::new()
        .project("test/project")
        .forge(forge)
        .platform(platforms::Platform::find("x86_64-unknown-linux-musl").unwrap())
        .api_base_url(&url)
        .min_age_days(7)
        .build()?;
    let asset = ubi.asset().await?;
    assert_eq!(asset.name, "project-Linux-x86_64-v2.0.0.tar.gz");

    m.assert_async().await;

    Ok(())
}

fn min_age_ubi(api_base_url: &str) -> Result<crate::Ubi<'_>> {
    UbiBuilder::new()
        .project("test/project")
        .platform(platforms::Platform::find("x86_64-unknown-linux-musl").unwrap())
        .api_base_url(api_base_url)
        .min_age_days(7)
        .build()
}

// Mocks a page with one release that is too new for `--min-age-days 7`, with a `next` link to
// `next_url`.
async fn mock_new_releases_page(server: &mut Server, next_url: &str) -> Result<mockito::Mock> {
    let body = serde_json::json!([{
        "assets": [{
            "browser_download_url": "https://api.github.com/repos/test/project/releases/assets/1",
            "name": "project-Linux-x86_64-v2.0.0.tar.gz",
        }],
        "published_at": (chrono::Utc::now() - chrono::Duration::days(1)).to_rfc3339(),
    }]);

    Ok(server
        .mock("GET", "/repos/test/project/releases")
        .match_query(mockito::Matcher::Any)
        .with_status(reqwest::StatusCode::OK.as_u16() as usize)
        .with_header("link", &format!(r#"<{next_url}>; rel="next""#))
        .with_body(body.to_string())
        .create_async()
        .await)
}
