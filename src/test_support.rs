use zbus::{connection::Builder, object_server::Interface, Connection};

pub async fn peer_pair(service: impl Interface, path: &'static str) -> (Connection, Connection) {
    let (server, client) = std::os::unix::net::UnixStream::pair().unwrap();
    let server = Builder::unix_stream(server)
        .server(zbus::Guid::generate())
        .p2p()
        .serve_at(path, service)
        .build();
    let client = Builder::unix_stream(client).p2p().build();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::try_join!(server, client).unwrap()
    })
    .await
    .unwrap()
}

pub struct SessionBus {
    _daemon: tokio::process::Child,
    address: String,
}

impl SessionBus {
    pub async fn start() -> Self {
        use std::process::Stdio;
        use tokio::io::{AsyncBufReadExt, BufReader};

        let mut daemon = tokio::process::Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut address = String::new();
        let mut stdout = BufReader::new(daemon.stdout.take().unwrap());
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            stdout.read_line(&mut address),
        )
        .await
        .unwrap()
        .unwrap();
        Self {
            _daemon: daemon,
            address: address.trim().to_owned(),
        }
    }

    pub fn builder(&self) -> Builder<'_> {
        Builder::address(self.address())
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub async fn client(&self) -> Connection {
        self.builder().build().await.unwrap()
    }
}
