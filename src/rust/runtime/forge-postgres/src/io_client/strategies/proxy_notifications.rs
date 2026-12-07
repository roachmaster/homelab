//! Runs the confirmed LISTEN session and delivers its messages to the proxy.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_util::future::{select, Either};
use tokio::runtime::Runtime;
use tokio_postgres::{AsyncMessage, Config};

use crate::io_client::ProxyNotice;

pub(super) fn listen(
    runtime: &Runtime,
    config: &Config,
    channel: &str,
    stop: &AtomicBool,
    notice: &(dyn Fn(ProxyNotice) + Send + Sync),
    ready: &(dyn Fn(bool) + Send + Sync),
) {
    runtime.block_on(async {
        let Ok((client, mut connection)) = super::open(config).await else {
            return;
        };
        let messages = async {
            while !stop.load(Ordering::Acquire) {
                let message = tokio::time::timeout(
                    Duration::from_millis(250),
                    std::future::poll_fn(|cx| connection.poll_message(cx)),
                )
                .await;
                match message {
                    Ok(Some(Ok(AsyncMessage::Notification(note)))) => notice(ProxyNotice {
                        channel: note.channel().to_owned(),
                        payload: note.payload().to_owned(),
                        pid: note.process_id(),
                    }),
                    Ok(Some(Err(_))) | Ok(None) => break,
                    _ => {}
                }
            }
        };
        let command = format!("LISTEN {channel}");
        let setup = tokio::time::timeout(Duration::from_secs(5), async {
            super::schema_check::check(&client, "forge_pg_proxy").await?;
            client
                .batch_execute(&command)
                .await
                .map_err(crate::error::AdapterError::from)
        });
        futures_util::pin_mut!(messages, setup);
        if let Either::Right((Ok(Ok(())), messages)) = select(messages, setup).await {
            ready(true);
            messages.await;
        }
        ready(false);
    });
}
