//! Attachment transfers on authorized sync sessions. Markdown remains in Automerge.
use super::{
    network::{read_frame, write_frame},
    store::err,
};
use crate::attachments::{Images, MAX_BYTES, MAX_FILES, WORKSPACE_BYTES, valid_key, verify};
use iroh::endpoint::{RecvStream, SendStream};
use std::{
    collections::BTreeSet,
    io,
    sync::{Arc, Mutex},
};

const INVENTORY_BYTES: usize = MAX_FILES * 75 + 2;
type Keys = BTreeSet<String>;

#[derive(Default)]
pub(super) struct AttachmentSync {
    pub local: Arc<Images>,
    pub incoming: Inbox,
}

#[derive(Clone, Default)]
pub(super) struct Inbox(Arc<Mutex<Images>>);

impl Inbox {
    pub(super) fn take(&self) -> Images {
        std::mem::take(&mut *self.0.lock().unwrap())
    }

    fn enqueue(&self, images: Images) {
        let mut pending = self.0.lock().unwrap();
        let mut total: usize = pending.values().map(|bytes| bytes.len()).sum();
        for (key, bytes) in images {
            if pending.len() < MAX_FILES
                && total + bytes.len() <= WORKSPACE_BYTES
                && !pending.contains_key(&key)
            {
                total += bytes.len();
                pending.insert(key, bytes);
            }
        }
    }
}

async fn write_keys(send: &mut SendStream, keys: &Keys) -> io::Result<()> {
    write_frame(send, &serde_json::to_vec(keys).map_err(err)?).await
}

async fn read_keys(recv: &mut RecvStream) -> io::Result<Keys> {
    let bytes = read_frame(recv, INVENTORY_BYTES).await?;
    let keys: Vec<String> = serde_json::from_slice(&bytes).map_err(err)?;
    if keys.len() > MAX_FILES || keys.iter().any(|key| !valid_key(key)) {
        return Err(err("Invalid attachment inventory"));
    }
    let len = keys.len();
    let keys: Keys = keys.into_iter().collect();
    if len != keys.len() {
        return Err(err("Repeated entries in attachment inventory"));
    }
    Ok(keys)
}

async fn offer(
    send: &mut SendStream,
    recv: &mut RecvStream,
    local: &Images,
    referenced: &Keys,
) -> io::Result<()> {
    let available: Keys = local
        .keys()
        .filter(|key| referenced.contains(*key))
        .cloned()
        .collect();
    write_keys(send, &available).await?;
    let requested = read_keys(recv).await?;
    if !requested.is_subset(&available) {
        return Err(err("Requested attachment was not offered"));
    }
    for key in requested {
        write_frame(send, &local[&key]).await?;
    }
    Ok(())
}

async fn receive(
    send: &mut SendStream,
    recv: &mut RecvStream,
    local: &Images,
    referenced: &Keys,
    inbox: &Inbox,
) -> io::Result<()> {
    let available = read_keys(recv).await?;
    let requested: Keys = available
        .intersection(referenced)
        .filter(|key| !local.contains_key(*key))
        .cloned()
        .collect();
    write_keys(send, &requested).await?;
    let mut received = Images::new();
    let mut total = 0;
    for key in requested {
        let bytes = read_frame(recv, MAX_BYTES.min(WORKSPACE_BYTES - total)).await?;
        verify(&key, &bytes)?;
        total += bytes.len();
        received.insert(key, bytes.into());
    }
    inbox.enqueue(received);
    Ok(())
}

pub(super) async fn exchange(
    send: &mut SendStream,
    recv: &mut RecvStream,
    local: &Images,
    referenced: &Keys,
    inbox: &Inbox,
    initiator: bool,
) -> io::Result<()> {
    if initiator {
        offer(send, recv, local, referenced).await?;
        receive(send, recv, local, referenced, inbox).await?;
    } else {
        receive(send, recv, local, referenced, inbox).await?;
        offer(send, recv, local, referenced).await?;
    }
    Ok(())
}
