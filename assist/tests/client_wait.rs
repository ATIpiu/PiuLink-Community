#![cfg(feature = "client")]

use piulink_assist::client::{open, read};
use std::{net::TcpListener, process::Command, thread, time::Duration};
use tungstenite::{Message, accept, stream::MaybeTlsStream};

#[test]
#[ignore = "opens two local WebSockets and waits past the original 30s timeout"]
fn both_assist_roles_survive_silent_confirmation() {
    if std::env::var_os("PIULINK_ASSIST_WAIT_TEST_CHILD").is_some() {
        assert!(
            std::env::var("PIULINK_ASSIST_URL")
                .unwrap()
                .starts_with("ws://127.0.0.1:")
        );
        let mut roles = [open("user").unwrap(), open("join").unwrap()];
        for (socket, budget) in roles.iter_mut().zip([615, 135]) {
            let MaybeTlsStream::Plain(tcp) = socket.get_ref() else {
                panic!("expected loopback WS")
            };
            assert_eq!(
                tcp.read_timeout().unwrap(),
                Some(Duration::from_secs(budget))
            );
            assert_eq!(read(socket).unwrap(), "confirmed");
        }
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "both_assist_roles_survive_silent_confirmation",
        ])
        .env("PIULINK_ASSIST_WAIT_TEST_CHILD", "1")
        .env(
            "PIULINK_ASSIST_URL",
            format!("ws://{}", listener.local_addr().unwrap()),
        )
        .spawn()
        .unwrap();
    let server = thread::spawn(move || {
        let mut peers: Vec<_> = listener
            .incoming()
            .take(2)
            .map(|conn| accept(conn.unwrap()).unwrap())
            .collect();
        thread::sleep(Duration::from_secs(32));
        for peer in &mut peers {
            peer.send(Message::text("confirmed")).unwrap();
        }
    });
    assert!(child.wait().unwrap().success());
    server.join().unwrap();
}
