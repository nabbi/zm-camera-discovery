//! Reolink's own protocol on TCP 9000: some models speak nothing else.
//!
//! The first message of a login only asks for a nonce. It carries no user name
//! or password, so it can't count as a failed login.

use std::net::Ipv4Addr;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

const MAGIC: [u8; 4] = [0xf0, 0xde, 0xbc, 0x0a];

pub async fn answers(ip: Ipv4Addr, port: u16) -> bool {
    let talk = async {
        let mut tcp = TcpStream::connect((ip, port)).await.ok()?;
        let mut hello = Vec::from(MAGIC);
        hello.extend_from_slice(&1u32.to_le_bytes()); // login
        hello.extend_from_slice(&[0; 8]); // no body, channel 0
        hello.extend_from_slice(&0xdc12u16.to_le_bytes()); // encryption offered
        hello.extend_from_slice(&0x6514u16.to_le_bytes()); // legacy header
        tcp.write_all(&hello).await.ok()?;
        let mut head = [0u8; 8];
        tcp.read_exact(&mut head).await.ok()?;
        Some(head[..4] == MAGIC && head[4..] == 1u32.to_le_bytes())
    };
    timeout(Duration::from_secs(4), talk)
        .await
        .ok()
        .flatten()
        .unwrap_or(false)
}
