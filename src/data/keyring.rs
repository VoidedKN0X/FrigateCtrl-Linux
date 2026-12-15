// SPDX-License-Identifier: GPL-3.0-only
//! Secrets in the phone's keyring (Secret Service, gnome-keyring): the Linux counterpart of the
//! Android Keystore. Every item is tagged with the app id and a kind.

use std::collections::HashMap;

use tokio::sync::OnceCell;

static KR: OnceCell<Option<oo7::Keyring>> = OnceCell::const_new();

async fn keyring() -> Option<&'static oo7::Keyring> {
    KR.get_or_init(|| async {
        // At most 15 s (no Secret Service, an unlock prompt nobody answers), so nothing waits for ever.
        let open = tokio::time::timeout(std::time::Duration::from_secs(15), async {
            let k = oo7::Keyring::new().await?;
            let _ = k.unlock().await;
            Ok::<_, oo7::Error>(k)
        });
        match open.await {
            Ok(Ok(k)) => Some(k),
            Ok(Err(e)) => {
                tracing::warn!("keyring unavailable: {e}");
                None
            }
            Err(_) => {
                tracing::warn!("keyring unavailable: no answer in 15 s");
                None
            }
        }
    })
    .await
    .as_ref()
}

fn attrs(kind: &str) -> HashMap<&str, &str> {
    HashMap::from([("application", crate::app_id()), ("kind", kind)])
}

pub async fn get(kind: &str) -> Option<Vec<u8>> {
    let kr = keyring().await?;
    let items = kr.search_items(&attrs(kind)).await.ok()?;
    let s = items.first()?.secret().await.ok()?;
    Some(s.to_vec())
}

/// Like [get], but tells "the keyring has none" (Ok(None)) apart from "it can't be read" (Err).
pub async fn read(kind: &str) -> Result<Option<Vec<u8>>, ()> {
    let kr = keyring().await.ok_or(())?;
    let items = kr.search_items(&attrs(kind)).await.map_err(|_| ())?;
    let Some(item) = items.first() else { return Ok(None) };
    item.secret().await.map(|s| Some(s.to_vec())).map_err(|_| ())
}

pub async fn set(kind: &str, label: &str, value: &[u8]) -> bool {
    let Some(kr) = keyring().await else { return false };
    kr.create_item(label, &attrs(kind), value.to_vec(), true).await.is_ok()
}

pub async fn delete(kind: &str) {
    if let Some(kr) = keyring().await {
        let _ = kr.delete(&attrs(kind)).await;
    }
}
