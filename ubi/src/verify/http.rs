use reqwest::Response;
use std::time::Duration;

// The signed files we fetch are a few kilobytes each. This is far more than any real one, and it
// stops a bad server from making us hold a huge file in memory.
pub(super) const MAX_FILE_BYTES: usize = 10 * 1024 * 1024;

// These files come from a host that something unsigned names, like an API response or a release
// link, and our HTTP client has no timeout of its own, so that a big download can take as long as
// it needs. Without this, a host that sends its answer very slowly could hang an install.
pub(super) const TIMEOUT: Duration = Duration::from_secs(30);

// Reads the body a piece at a time, and returns `None` as soon as it is bigger than `max`. A server
// does not have to say how long its answer is, so this is the only way to never hold more than
// `max` bytes of it.
pub(super) async fn read_body_up_to(
    resp: &mut Response,
    max: usize,
) -> reqwest::Result<Option<Vec<u8>>> {
    let mut body = vec![];
    while let Some(chunk) = resp.chunk().await? {
        if body.len() + chunk.len() > max {
            return Ok(None);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Some(body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use mockito::Server;
    use reqwest::Client;

    #[rstest::rstest]
    #[case::smaller(21, Some(20))]
    #[case::same_size(20, Some(20))]
    #[case::bigger(19, None)]
    // Each piece of the body fits, but the whole body does not.
    #[case::bigger_in_total(15, None)]
    #[test_log::test(tokio::test)]
    async fn read_body_up_to_stops_at_the_limit(
        #[case] max: usize,
        #[case] expect_len: Option<usize>,
    ) -> Result<()> {
        let mut server = Server::new_async().await;
        server
            .mock("GET", "/body")
            .with_status(200)
            .with_chunked_body(|w| {
                // The flush sends the first half on its own, so that the body comes in two pieces.
                w.write_all(&[b'x'; 10])?;
                w.flush()?;
                w.write_all(&[b'x'; 10])
            })
            .create_async()
            .await;

        let mut resp = Client::new()
            .get(format!("{}/body", server.url()))
            .send()
            .await?;
        let body = read_body_up_to(&mut resp, max).await?;
        assert_eq!(body.map(|b| b.len()), expect_len);
        Ok(())
    }
}
