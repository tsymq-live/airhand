use airhand_lib::host::{HostCode, HostService};
use airhand_lib::status;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter("info,quinn=warn")
        .init();
    #[cfg(windows)]
    airhand_lib::host::capture::ignore_gpu_preference();
    let hub = status::new_hub();
    let _host = HostService::start(hub.clone(), HostCode::default());
    let mut rx = hub.subscribe();
    loop {
        let st = rx.borrow_and_update().clone();
        println!(
            "server: {:?} code: {:?} pairing: {:?} controllers: {:?}",
            st.host.server, st.host.code, st.host.pairing, st.host.controllers
        );
        if rx.changed().await.is_err() {
            break;
        }
    }
}
