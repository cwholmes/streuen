#![allow(dead_code)]

use std::time::Duration;

use streuen_chat::app::ToApp;
use streuen_chat::{ChatApp, NetworkAddr};

pub async fn wait_for_listen_addr(app: &mut ChatApp) -> NetworkAddr {
    for _ in 0..100 {
        for ev in app.drain_events() {
            if let ToApp::ListeningOn(addr) = ev {
                return addr;
            }
        }
        if let Some(addr) = app.listen_addrs().first().cloned() {
            return addr;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timed out waiting for listen address");
}
