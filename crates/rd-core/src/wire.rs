//! Length-prefixed messages. The length is checked before any memory is reserved,
//! so a peer cannot make us allocate a large buffer with a forged header.

use anyhow::{Result, bail};
use serde::{Serialize, de::DeserializeOwned};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Limit before the session is authorised.
pub const MAX_PRE_AUTH: usize = 64 * 1024;
/// Limit for control messages in a session.
pub const MAX_CONTROL: usize = 4 * 1024 * 1024;
/// Limit for one video frame message.
pub const MAX_FRAME: usize = 64 * 1024 * 1024;

pub async fn write_msg<W, T>(w: &mut W, msg: &T) -> Result<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let body = postcard::to_allocvec(msg)?;
    if body.len() > MAX_FRAME {
        bail!("message too large to send");
    }
    w.write_all(&(body.len() as u32).to_le_bytes()).await?;
    w.write_all(&body).await?;
    Ok(())
}

/// Read one message. Returns `Ok(None)` on a clean end of stream.
pub async fn read_msg<R, T>(r: &mut R, max: usize) -> Result<Option<T>>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut len = [0u8; 4];
    match r.read_exact(&mut len).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let n = u32::from_le_bytes(len) as usize;
    if n > max {
        bail!("peer sent a {n} byte message; the limit here is {max}");
    }
    let mut buf = vec![0u8; n];
    r.read_exact(&mut buf).await?;
    Ok(Some(postcard::from_bytes(&buf)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::C2H;

    #[tokio::test]
    async fn round_trip_and_limits() {
        let (mut a, mut b) = tokio::io::duplex(1 << 20);
        write_msg(&mut a, &C2H::PointerMove { x: 5, y: 6 }).await.unwrap();
        let m: C2H = read_msg(&mut b, MAX_PRE_AUTH).await.unwrap().unwrap();
        assert_eq!(m, C2H::PointerMove { x: 5, y: 6 });

        // A forged header asking for 1 GB is refused before allocating.
        a.write_all(&(1_000_000_000u32).to_le_bytes()).await.unwrap();
        let r: Result<Option<C2H>> = read_msg(&mut b, MAX_PRE_AUTH).await;
        assert!(r.unwrap_err().to_string().contains("limit"));

        drop(a);
        let end: Option<C2H> = read_msg(&mut b, MAX_PRE_AUTH).await.unwrap();
        assert!(end.is_none());
    }
}
