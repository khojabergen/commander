use super::forward::{Destination, Local, Tunnel};
use super::*;
use crate::db;
use crate::model::{Forward, HostInput, KeyKind};
use crate::sftp::Fs;
use russh::keys::PublicKey;
use russh::server::{self, Auth, Msg, VerifiedPublicKey};
use russh::{Channel, ChannelId};
use russh_sftp::protocol::{
    self as sftp, Attrs, Data, FileAttributes, Name, OpenFlags, Packet, Status, StatusCode, Version,
};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::time::timeout;

pub(crate) const HOST_KEY_A: &str = "-----BEGIN OPENSSH PRIVATE KEY-----
b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW
QyNTUxOQAAACA5RuLETB19dx4SHp2HO6KzA8yfcXHkQ1B1lBMVOW05qQAAAIi0mfsntJn7
JwAAAAtzc2gtZWQyNTUxOQAAACA5RuLETB19dx4SHp2HO6KzA8yfcXHkQ1B1lBMVOW05qQ
AAAEAIluOAbRvMZUc/7ypZXUwxwDCfHnzIojgZnYpoXz3xfzlG4sRMHX13HhIenYc7orMD
zJ9xceRDUHWUExU5bTmpAAAAAAECAwQF
-----END OPENSSH PRIVATE KEY-----
";

const HOST_KEY_B: &str = "-----BEGIN OPENSSH PRIVATE KEY-----
b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW
QyNTUxOQAAACCm9HbNFyd4xxXj7L2073XdcRsVLaIcuTM4Ljd6d/Ss+wAAAIgnzzQQJ880
EAAAAAtzc2gtZWQyNTUxOQAAACCm9HbNFyd4xxXj7L2073XdcRsVLaIcuTM4Ljd6d/Ss+w
AAAEDTKNB6ZkOxdMLMwe7RwVCMRpVLHY77NmYjwys48FylVKb0ds0XJ3jHFePsvbTvdd1x
GxUtohy5MzguN3p39Kz7AAAAAAECAwQF
-----END OPENSSH PRIVATE KEY-----
";

const CLIENT_KEY: &str = "-----BEGIN OPENSSH PRIVATE KEY-----
b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW
QyNTUxOQAAACDhQrscA2vyYAXpyfI0jT+zZdp9nhd2dicensKAn4+46AAAAJhgut0mYLrd
JgAAAAtzc2gtZWQyNTUxOQAAACDhQrscA2vyYAXpyfI0jT+zZdp9nhd2dicensKAn4+46A
AAAEAHQyukVxhT1knmWTXUDSkdBb6CtX13ccmvLRFGwCzvCOFCuxwDa/JgBenJ8jSNP7Nl
2n2eF3Z2Jx6ewoCfj7joAAAADnRlc3RAY29tbWFuZGVyAQIDBAUGBw==
-----END OPENSSH PRIVATE KEY-----
";

type ServerResult<T> = std::result::Result<T, russh::Error>;

pub(crate) const PASSWORD: &str = "s3cret";
pub(crate) const WAIT: Duration = Duration::from_secs(10);
pub(crate) const ACCEPT_ONCE: HostKeyAnswer = HostKeyAnswer {
    accept: true,
    remember: false,
};
const REMEMBER: HostKeyAnswer = HostKeyAnswer {
    accept: true,
    remember: true,
};

#[derive(Clone)]
struct Server {
    client_key: PublicKey,
    sizes: mpsc::UnboundedSender<(u32, u32)>,
    channels: Arc<Mutex<HashMap<ChannelId, Channel<Msg>>>>,
    tunnels: Arc<Mutex<HashSet<ChannelId>>>,
    /// Channels running `cat`: they echo their input and exit 0 at its end.
    cats: Arc<Mutex<HashSet<ChannelId>>>,
    sftp_root: Option<PathBuf>,
}

impl server::Handler for Server {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> ServerResult<Auth> {
        Ok(if user == "alice" && password == PASSWORD {
            Auth::Accept
        } else {
            Auth::Reject {
                proceed_with_methods: Some(
                    (&[MethodKind::PublicKey, MethodKind::Password][..]).into(),
                ),
                partial_success: false,
            }
        })
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> ServerResult<Auth> {
        Ok(
            if user == "alice" && key.public_key.key_data() == self.client_key.key_data() {
                Auth::Accept
            } else {
                Auth::reject()
            },
        )
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _session: &mut server::Session,
    ) -> ServerResult<()> {
        lock(&self.channels).insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        _host_to_connect: &str,
        port_to_connect: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: server::ChannelOpenHandle,
        _session: &mut server::Session,
    ) -> ServerResult<()> {
        let Ok(port) = u16::try_from(port_to_connect) else {
            return Ok(());
        };
        let Ok(mut socket) = TcpStream::connect(("127.0.0.1", port)).await else {
            return Ok(());
        };
        lock(&self.tunnels).insert(channel.id());
        reply.accept().await;
        tokio::spawn(async move {
            let _ = tokio::io::copy_bidirectional(&mut socket, &mut channel.into_stream()).await;
        });
        Ok(())
    }

    /// Stands in for a server socket with the TCP port at the end of `/tcp/<port>`.
    async fn channel_open_direct_streamlocal(
        &mut self,
        channel: Channel<Msg>,
        socket_path: &str,
        reply: server::ChannelOpenHandle,
        session: &mut server::Session,
    ) -> ServerResult<()> {
        let Some(port) = socket_path
            .strip_prefix("/tcp/")
            .and_then(|p| p.parse().ok())
        else {
            return Ok(());
        };
        self.channel_open_direct_tcpip(channel, "127.0.0.1", port, "", 0, reply, session)
            .await
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut server::Session,
    ) -> ServerResult<()> {
        // The shell is served through `data`; an unread channel handle would stall large pastes.
        lock(&self.channels).remove(&channel);
        session.channel_success(channel)
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut server::Session,
    ) -> ServerResult<()> {
        lock(&self.channels).remove(&channel);
        session.channel_success(channel)?;
        let (stdout, stderr, code) = match data {
            b"echo hi" => ("hi\n", "", 0),
            b"mixed" => {
                session.data(channel, b"a".to_vec())?;
                session.extended_data(channel, 1, b"b".to_vec())?;
                ("c", "", 0)
            }
            b"hang" => return Ok(()),
            b"cat" => {
                lock(&self.cats).insert(channel);
                return Ok(());
            }
            _ => ("", "command not found\n", 127),
        };
        session.data(channel, stdout.as_bytes().to_vec())?;
        session.extended_data(channel, 1, stderr.as_bytes().to_vec())?;
        session.exit_status_request(channel, code)?;
        session.eof(channel)?;
        session.close(channel)
    }

    async fn subsystem_request(
        &mut self,
        channel: ChannelId,
        name: &str,
        session: &mut server::Session,
    ) -> ServerResult<()> {
        let handle = lock(&self.channels).remove(&channel);
        match (name, handle, &self.sftp_root) {
            ("sftp", Some(handle), Some(root)) => {
                session.channel_success(channel)?;
                let files = Files {
                    root: root.clone(),
                    open: HashMap::new(),
                    next: 0,
                };
                russh_sftp::server::run(handle.into_stream(), files).await;
                Ok(())
            }
            _ => session.channel_failure(channel),
        }
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut server::Session,
    ) -> ServerResult<()> {
        if lock(&self.cats).contains(&channel) {
            return session.data(channel, data.to_vec());
        }
        // The SFTP server runs no shell, and tunnel data belongs to the tunnel alone.
        if self.sftp_root.is_some() || lock(&self.tunnels).contains(&channel) {
            return Ok(());
        }
        // A full echo of a large paste would block this single-loop server on its own writes.
        let echo = if data.len() > 1024 {
            &data[data.len() - 1..]
        } else {
            data
        };
        session.data(channel, echo.to_vec())
    }

    async fn channel_eof(
        &mut self,
        channel: ChannelId,
        session: &mut server::Session,
    ) -> ServerResult<()> {
        if lock(&self.cats).remove(&channel) {
            session.exit_status_request(channel, 0)?;
            session.eof(channel)?;
            session.close(channel)?;
        }
        Ok(())
    }

    async fn window_change_request(
        &mut self,
        _channel: ChannelId,
        cols: u32,
        rows: u32,
        _pix_width: u32,
        _pix_height: u32,
        _session: &mut server::Session,
    ) -> ServerResult<()> {
        let _ = self.sizes.send((cols, rows));
        Ok(())
    }
}

/// The SFTP side of the test server: files under `root`, which the client sees as `/`.
struct Files {
    root: PathBuf,
    open: HashMap<String, Held>,
    next: u64,
}

enum Held {
    File(std::fs::File),
    Dir(Vec<sftp::File>),
}

type SftpResult<T> = std::result::Result<T, StatusCode>;

impl Files {
    fn path(&self, path: &str) -> PathBuf {
        self.root.join(path.trim_start_matches('/'))
    }

    fn keep(&mut self, id: u32, held: Held) -> sftp::Handle {
        self.next += 1;
        let handle = self.next.to_string();
        self.open.insert(handle.clone(), held);
        sftp::Handle { id, handle }
    }

    fn file(&mut self, handle: &str) -> SftpResult<&mut std::fs::File> {
        match self.open.get_mut(handle) {
            Some(Held::File(file)) => Ok(file),
            _ => Err(StatusCode::Failure),
        }
    }

    fn done(id: u32, result: std::io::Result<()>) -> SftpResult<Status> {
        result.map_err(status_code)?;
        Ok(Status {
            id,
            status_code: StatusCode::Ok,
            error_message: "Ok".into(),
            language_tag: "en-US".into(),
        })
    }
}

fn status_code(e: std::io::Error) -> StatusCode {
    match e.kind() {
        std::io::ErrorKind::NotFound => StatusCode::NoSuchFile,
        std::io::ErrorKind::PermissionDenied => StatusCode::PermissionDenied,
        _ => StatusCode::Failure,
    }
}

impl russh_sftp::server::Handler for Files {
    type Error = StatusCode;

    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }

    async fn open(
        &mut self,
        id: u32,
        filename: String,
        pflags: OpenFlags,
        _attrs: FileAttributes,
    ) -> SftpResult<sftp::Handle> {
        let options = std::fs::OpenOptions::from(pflags);
        let file = options.open(self.path(&filename)).map_err(status_code)?;
        Ok(self.keep(id, Held::File(file)))
    }

    async fn close(&mut self, id: u32, handle: String) -> SftpResult<Status> {
        self.open.remove(&handle);
        Self::done(id, Ok(()))
    }

    async fn read(&mut self, id: u32, handle: String, offset: u64, len: u32) -> SftpResult<Data> {
        let file = self.file(&handle)?;
        let mut data = vec![0; len as usize];
        file.seek(SeekFrom::Start(offset)).map_err(status_code)?;
        let read = file.read(&mut data).map_err(status_code)?;
        if read == 0 {
            return Err(StatusCode::Eof);
        }
        data.truncate(read);
        Ok(Data { id, data })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: String,
        offset: u64,
        data: Vec<u8>,
    ) -> SftpResult<Status> {
        let file = self.file(&handle)?;
        let written = file
            .seek(SeekFrom::Start(offset))
            .and_then(|_| file.write_all(&data));
        Self::done(id, written)
    }

    async fn opendir(&mut self, id: u32, path: String) -> SftpResult<sftp::Handle> {
        let mut files = Vec::new();
        for item in std::fs::read_dir(self.path(&path)).map_err(status_code)? {
            let item = item.map_err(status_code)?;
            let attrs = FileAttributes::from(&item.metadata().map_err(status_code)?);
            files.push(sftp::File::new(item.file_name().to_string_lossy(), attrs));
        }
        Ok(self.keep(id, Held::Dir(files)))
    }

    async fn readdir(&mut self, id: u32, handle: String) -> SftpResult<Name> {
        match self.open.get_mut(&handle) {
            Some(Held::Dir(files)) if !files.is_empty() => Ok(Name {
                id,
                files: std::mem::take(files),
            }),
            Some(Held::Dir(_)) => Err(StatusCode::Eof),
            _ => Err(StatusCode::Failure),
        }
    }

    async fn stat(&mut self, id: u32, path: String) -> SftpResult<Attrs> {
        let meta = std::fs::metadata(self.path(&path)).map_err(status_code)?;
        let attrs = FileAttributes::from(&meta);
        Ok(Attrs { id, attrs })
    }

    async fn lstat(&mut self, id: u32, path: String) -> SftpResult<Attrs> {
        self.stat(id, path).await
    }

    async fn mkdir(&mut self, id: u32, path: String, _attrs: FileAttributes) -> SftpResult<Status> {
        Self::done(id, std::fs::create_dir(self.path(&path)))
    }

    async fn rmdir(&mut self, id: u32, path: String) -> SftpResult<Status> {
        Self::done(id, std::fs::remove_dir(self.path(&path)))
    }

    async fn remove(&mut self, id: u32, filename: String) -> SftpResult<Status> {
        Self::done(id, std::fs::remove_file(self.path(&filename)))
    }

    async fn rename(&mut self, id: u32, oldpath: String, newpath: String) -> SftpResult<Status> {
        let (from, to) = (self.path(&oldpath), self.path(&newpath));
        // Like OpenSSH's sftp-server, a plain rename never replaces an existing file.
        if to.exists() {
            return Err(StatusCode::Failure);
        }
        Self::done(id, std::fs::rename(from, to))
    }

    async fn init(&mut self, _: u32, _: HashMap<String, String>) -> SftpResult<Version> {
        let mut version = Version::new();
        let name = "posix-rename@openssh.com".to_string();
        version.extensions.insert(name, "1".into());
        Ok(version)
    }

    async fn extended(&mut self, id: u32, request: String, data: Vec<u8>) -> SftpResult<Packet> {
        if request != "posix-rename@openssh.com" {
            return Err(StatusCode::OpUnsupported);
        }
        let (from, to): (String, String) =
            russh_sftp::de::from_bytes(&mut data.into()).map_err(|_| StatusCode::BadMessage)?;
        let renamed = std::fs::rename(self.path(&from), self.path(&to));
        Ok(Packet::Status(Self::done(id, renamed)?))
    }

    async fn realpath(&mut self, id: u32, path: String) -> SftpResult<Name> {
        let path = if path == "." { "/".into() } else { path };
        let files = vec![sftp::File::dummy(path)];
        Ok(Name { id, files })
    }
}

pub(crate) async fn serve(host_keys: &[&str]) -> (u16, mpsc::UnboundedReceiver<(u32, u32)>) {
    let (sizes, sizes_rx) = mpsc::unbounded_channel();
    (listen(host_keys, sizes, None, None).await, sizes_rx)
}

/// A test server for one connection that serves SFTP over the files under `root`.
pub(crate) async fn serve_sftp(root: &Path) -> u16 {
    let (sizes, _) = mpsc::unbounded_channel();
    listen(&[HOST_KEY_A], sizes, Some(root.to_path_buf()), None).await
}

/// Serves on `host_keys` and accepts `client_key`, or [`CLIENT_KEY`] when it is `None`.
async fn listen(
    host_keys: &[&str],
    sizes: mpsc::UnboundedSender<(u32, u32)>,
    sftp_root: Option<PathBuf>,
    client_key: Option<PublicKey>,
) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handler = Server {
        client_key: client_key.unwrap_or_else(|| {
            decode_secret_key(CLIENT_KEY, None)
                .unwrap()
                .public_key()
                .clone()
        }),
        sizes,
        channels: Arc::default(),
        tunnels: Arc::default(),
        cats: Arc::default(),
        sftp_root,
    };
    let configs: Vec<_> = host_keys
        .iter()
        .map(|key| {
            Arc::new(server::Config {
                keys: vec![decode_secret_key(key, None).unwrap()],
                auth_rejection_time: Duration::ZERO,
                auth_rejection_time_initial: Some(Duration::ZERO),
                ..Default::default()
            })
        })
        .collect();
    tokio::spawn(async move {
        for config in configs {
            let (socket, _) = listener.accept().await.unwrap();
            let handler = handler.clone();
            tokio::spawn(async move {
                if let Ok(session) = server::run_stream(config, socket, handler).await {
                    let _ = session.await;
                }
            });
        }
    });
    port
}

async fn stalling_server() -> (u16, oneshot::Receiver<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (kex_started, kex_started_rx) = oneshot::channel();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        socket.write_all(b"SSH-2.0-stall\r\n").await.unwrap();
        let mut kex_started = Some(kex_started);
        let mut seen = Vec::new();
        let mut buf = [0; 4096];
        while let Ok(n @ 1..) = socket.read(&mut buf).await {
            seen.extend_from_slice(&buf[..n]);
            let id_end = seen.windows(2).position(|w| w == b"\r\n");
            if id_end.is_some_and(|end| seen.len() > end + 2)
                && let Some(started) = kex_started.take()
            {
                let _ = started.send(());
            }
        }
    });
    (port, kex_started_rx)
}

pub(crate) fn temp_db() -> (tempfile::TempDir, Db) {
    let dir = tempfile::tempdir().unwrap();
    let conn = db::open(&dir.path().join("t.db")).unwrap();
    (dir, Arc::new(Mutex::new(conn)))
}

/// Stores the test servers' first host key for `port`, as accepting it in the app would.
pub(crate) fn trust(db: &Db, port: u16) {
    let key = decode_secret_key(HOST_KEY_A, None).unwrap();
    known_hosts::remember(&lock(db), "127.0.0.1", port, key.public_key()).unwrap();
}

pub(crate) fn password_target(port: u16, password: Option<&str>) -> Target {
    Target {
        address: "127.0.0.1".into(),
        port,
        username: "alice".into(),
        password: password.map(|p| Zeroizing::new(p.into())),
        key: None,
        jump: None,
    }
}

/// A server on a free local port that sends back whatever it receives.
async fn echo_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (mut read, mut write) = socket.split();
                let _ = tokio::io::copy(&mut read, &mut write).await;
            });
        }
    });
    port
}

#[derive(Debug, Default)]
struct Opened {
    checks: Vec<HostKeyCheck>,
    prompts: Vec<PromptKind>,
    closed: Option<String>,
}

async fn open(
    target: Target,
    db: &Db,
    host_key: HostKeyAnswer,
    answers: &[&str],
) -> (Session, mpsc::Receiver<Event>, Opened) {
    let (session, mut events) = Session::start(target, db.clone(), 80, 24);
    let mut opened = Opened::default();
    let mut answers = answers.iter();
    timeout(WAIT, async {
        while let Some(event) = events.recv().await {
            match event {
                Event::HostKey { check, reply, .. } => {
                    opened.checks.push(check);
                    let _ = reply.send(host_key);
                }
                Event::Prompt { kind, reply, .. } => {
                    opened.prompts.push(kind);
                    let _ = reply.send(answers.next().map(|a| a.to_string()));
                }
                Event::Connected => return,
                Event::Closed(reason) => {
                    opened.closed = Some(reason);
                    return;
                }
                Event::Data(_) => {}
            }
        }
    })
    .await
    .expect("session did not connect or close in time");
    (session, events, opened)
}

async fn ended(mut events: mpsc::Receiver<Event>) -> Option<String> {
    timeout(WAIT, async {
        let mut reason = None;
        while let Some(event) = events.recv().await {
            if let Event::Closed(text) = event {
                reason = Some(text);
            }
        }
        reason
    })
    .await
    .expect("session tasks did not end")
}

async fn read_until(events: &mut mpsc::Receiver<Event>, end: &[u8]) {
    let mut output = Vec::new();
    timeout(WAIT, async {
        while !output.ends_with(end) {
            if let Some(Event::Data(data)) = events.recv().await {
                output.extend(data);
            }
        }
    })
    .await
    .expect("output did not arrive");
}

async fn close(session: Session, events: mpsc::Receiver<Event>) {
    session.close();
    assert_eq!(ended(events).await.as_deref(), Some(CLOSED));
}

#[tokio::test]
async fn password_auth_accepts_prompts_and_gives_up() {
    let (port, _) = serve(&[HOST_KEY_A, HOST_KEY_A]).await;
    let (_dir, db) = temp_db();

    let (session, events, opened) = open(
        password_target(port, Some("wrong")),
        &db,
        ACCEPT_ONCE,
        &[PASSWORD],
    )
    .await;
    assert_eq!(opened.closed, None);
    assert_eq!(opened.prompts, vec![PromptKind::Password]);
    close(session, events).await;

    let (_session, events, opened) = open(
        password_target(port, None),
        &db,
        ACCEPT_ONCE,
        &["a", "b", "c"],
    )
    .await;
    assert_eq!(opened.prompts, vec![PromptKind::Password; 3]);
    assert_eq!(
        opened.closed.as_deref(),
        Some("Authentication failed after 3 attempts")
    );
    assert_eq!(ended(events).await, None);
}

#[tokio::test]
async fn key_auth_echoes_and_resizes() {
    let (port, mut sizes) = serve(&[HOST_KEY_A]).await;
    let dir = tempfile::tempdir().unwrap();
    let conn = db::open(&dir.path().join("t.db")).unwrap();
    let vault = Vault::new([3; 32]);
    let key = keys::insert(&conn, keys::parse(&vault, "k", CLIENT_KEY, None).unwrap()).unwrap();
    let host = hosts::create(
        &conn,
        &HostInput {
            group_id: None,
            name: "local".into(),
            address: "127.0.0.1".into(),
            port,
            username: "alice".into(),
            auth_kind: AuthKind::Key,
            key_id: Some(key.id),
            color: None,
            jump_host_id: None,
        },
    )
    .unwrap();
    let target = Target::from_host(&conn, &vault, &host.id).unwrap();
    let db = Arc::new(Mutex::new(conn));

    let (session, mut events, opened) = open(target, &db, ACCEPT_ONCE, &[]).await;
    assert_eq!(opened.closed, None);
    assert!(opened.prompts.is_empty());

    session.write(b"ping\r".to_vec());
    read_until(&mut events, b"ping\r").await;

    let mut paste = vec![b'x'; 8 << 20];
    paste.push(b'!');
    session.write(paste);
    read_until(&mut events, b"!").await;

    session.resize(120, 40);
    assert_eq!(timeout(WAIT, sizes.recv()).await.unwrap(), Some((120, 40)));
    close(session, events).await;
}

#[tokio::test]
async fn generated_ed25519_key_authenticates() {
    let dir = tempfile::tempdir().unwrap();
    let conn = db::open(&dir.path().join("t.db")).unwrap();
    let vault = Vault::new([7; 32]);
    let generated = keys::generate(&vault, "new", KeyKind::Ed25519, None).unwrap();
    let key = keys::insert(&conn, generated).unwrap();
    assert!(key.public_key.starts_with("ssh-ed25519 "));
    let public = PublicKey::from_openssh(&key.public_key).unwrap();
    let (sizes, _) = mpsc::unbounded_channel();
    let port = listen(&[HOST_KEY_A], sizes, None, Some(public)).await;
    let host = HostInput {
        group_id: None,
        name: "generated".into(),
        address: "127.0.0.1".into(),
        port,
        username: "alice".into(),
        auth_kind: AuthKind::Key,
        key_id: Some(key.id),
        color: None,
        jump_host_id: None,
    };
    let host = hosts::create(&conn, &host).unwrap();
    let target = Target::from_host(&conn, &vault, &host.id).unwrap();
    let db = Arc::new(Mutex::new(conn));

    let (session, events, opened) = open(target, &db, ACCEPT_ONCE, &[]).await;
    assert_eq!(opened.closed, None);
    assert!(opened.prompts.is_empty(), "no password fallback");
    close(session, events).await;
}

#[tokio::test]
async fn known_hosts_remember_then_refuse_changed_key() {
    let (port, _) = serve(&[HOST_KEY_A, HOST_KEY_A, HOST_KEY_B, HOST_KEY_B]).await;
    let (_dir, db) = temp_db();
    let fingerprint_of =
        |key: &str| known_hosts::fingerprint(decode_secret_key(key, None).unwrap().public_key());
    let target = || password_target(port, Some(PASSWORD));

    let (session, events, opened) = open(target(), &db, REMEMBER, &[]).await;
    assert_eq!(
        opened.checks,
        vec![HostKeyCheck::Unknown {
            fingerprint: fingerprint_of(HOST_KEY_A),
            key_type: "ssh-ed25519".into(),
        }]
    );
    assert!(fingerprint_of(HOST_KEY_A).starts_with("SHA256:"));
    close(session, events).await;

    let (session, events, opened) = open(target(), &db, ACCEPT_ONCE, &[]).await;
    assert!(opened.checks.is_empty(), "remembered key is known");
    assert_eq!(opened.closed, None);
    close(session, events).await;

    let (_session, events, opened) = open(target(), &db, ACCEPT_ONCE, &[]).await;
    let mismatch = HostKeyCheck::Mismatch {
        stored_fingerprint: fingerprint_of(HOST_KEY_A),
        new_fingerprint: fingerprint_of(HOST_KEY_B),
    };
    assert_eq!(opened.checks, vec![mismatch.clone()]);
    assert_eq!(
        opened.closed.as_deref(),
        Some("The server's host key has changed; connection refused")
    );
    assert_eq!(ended(events).await, None);

    let (session, events, opened) = open(target(), &db, REMEMBER, &[]).await;
    assert_eq!(opened.checks, vec![mismatch]);
    assert_eq!(opened.closed, None);
    close(session, events).await;
    let stored = known_hosts::check(
        &lock(&db),
        "127.0.0.1",
        port,
        decode_secret_key(HOST_KEY_B, None).unwrap().public_key(),
    )
    .unwrap();
    assert_eq!(stored, HostKeyCheck::Known);
}

#[tokio::test]
async fn stalled_handshake_ends_on_close_or_timeout() {
    let (_dir, db) = temp_db();

    let (port, kex_started) = stalling_server().await;
    let (session, events) = Session::start(password_target(port, None), db.clone(), 80, 24);
    timeout(WAIT, kex_started).await.unwrap().unwrap();
    close(session, events).await;

    let (port, kex_started) = stalling_server().await;
    let (_session, events) = Session::start(password_target(port, None), db, 80, 24);
    timeout(WAIT, kex_started).await.unwrap().unwrap();
    tokio::time::pause();
    tokio::time::advance(CONNECT_TIMEOUT).await;
    assert_eq!(
        ended(events).await,
        Some(format!("Timed out connecting to 127.0.0.1:{port}"))
    );
}

#[tokio::test]
async fn exec_runs_commands_and_stops_at_the_timeout() {
    let (port, _) = serve(&[HOST_KEY_A; 3]).await;
    let (_dir, db) = temp_db();
    trust(&db, port);
    let run = |command: &'static str, limit| {
        let db = db.clone();
        async move {
            exec(
                &password_target(port, Some(PASSWORD)),
                db,
                command,
                limit,
                None,
            )
            .await
        }
    };

    let hi = run("echo hi", WAIT).await.unwrap();
    assert_eq!((hi.stdout.as_str(), hi.exit_code), ("hi\n", Some(0)));
    let failed = run("nope", WAIT).await.unwrap();
    assert_eq!(failed.exit_code, Some(127));
    assert_eq!(failed.stderr, "command not found\n");
    let limit = Duration::from_millis(300);
    assert!(matches!(run("hang", limit).await, Err(Error::Timeout(d)) if d == limit));
}

#[tokio::test]
async fn exec_tap_sees_output_in_order() {
    let (port, _) = serve(&[HOST_KEY_A; 3]).await;
    let (_dir, db) = temp_db();
    trust(&db, port);
    let mut seen = Vec::new();
    let mut tap = |err: bool, data: &[u8]| seen.push((err, data.to_vec()));
    let target = password_target(port, Some(PASSWORD));

    let ran = exec(&target, db, "mixed", WAIT, Some(&mut tap))
        .await
        .unwrap();

    assert_eq!((ran.stdout.as_str(), ran.stderr.as_str()), ("ac", "b"));
    let expected = [
        (false, b"a".to_vec()),
        (true, b"b".to_vec()),
        (false, b"c".to_vec()),
    ];
    assert_eq!(seen, expected);
}

#[tokio::test]
async fn exec_refuses_untrusted_hosts_and_missing_secrets() {
    let (port, _) = serve(&[HOST_KEY_A; 3]).await;
    let (_dir, db) = temp_db();
    let run = |password: Option<&'static str>| {
        let db = db.clone();
        async move { exec(&password_target(port, password), db, "echo hi", WAIT, None).await }
    };

    let refused = run(Some(PASSWORD)).await.unwrap_err();
    assert!(matches!(refused, Error::Untrusted));
    assert_eq!(
        refused.to_string(),
        "connect once from the Commander app to trust this host"
    );
    let stored: i64 = lock(&db)
        .query_row("SELECT count(*) FROM known_hosts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(stored, 0, "an untrusted key is never stored");

    trust(&db, port);
    assert!(matches!(run(None).await, Err(Error::NoSecret)));
    assert!(matches!(run(Some("wrong")).await, Err(Error::NoSecret)));
}

#[tokio::test]
async fn local_forward_carries_traffic_and_stop_frees_the_port() {
    let (port, _) = serve(&[HOST_KEY_A]).await;
    let (_dir, db) = temp_db();
    trust(&db, port);
    let (tunnel, mut events) = Tunnel::start(password_target(port, Some(PASSWORD)), db);
    let connected = timeout(WAIT, events.recv()).await.unwrap();
    assert!(matches!(connected, Some(Event::Connected)));

    let local_port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .unwrap()
        .port();
    let rule = Forward {
        id: "db".into(),
        host_id: "web".into(),
        name: String::new(),
        bind_addr: "127.0.0.1".into(),
        bind_port: local_port,
        target_host: "127.0.0.1".into(),
        target_port: echo_server().await,
        auto_start: false,
        sort: 0,
    };
    let local = Local::start(&rule, &tunnel, || {}).unwrap();
    let Err(taken) = Local::start(&rule, &tunnel, || {}) else {
        panic!("a second listener on the same port");
    };
    assert_eq!(
        taken.to_string(),
        format!("port {local_port} is already in use")
    );

    let mut socket = TcpStream::connect(("127.0.0.1", local_port)).await.unwrap();
    socket.write_all(b"through the tunnel").await.unwrap();
    let mut echoed = [0; 18];
    timeout(WAIT, socket.read_exact(&mut echoed))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&echoed, b"through the tunnel");
    assert_eq!(local.connections(), 1);
    drop(socket);
    timeout(WAIT, async {
        while local.connections() > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the closed connection is not counted");
    assert_eq!(local.error(), None);

    let free_port = || {
        std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .unwrap()
            .port()
    };
    let dead = Forward {
        bind_port: free_port(),
        target_port: free_port(),
        ..rule.clone()
    };
    let refused = Local::start(&dead, &tunnel, || {}).unwrap();
    drop(
        TcpStream::connect(("127.0.0.1", dead.bind_port))
            .await
            .unwrap(),
    );
    timeout(WAIT, async {
        while refused.error().is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("a refused channel is not reported");
    refused.stop().await;

    local.stop().await;
    std::net::TcpListener::bind(("127.0.0.1", local_port)).expect("stop frees the port");
    drop(tunnel);
    let closed = timeout(WAIT, events.recv()).await.unwrap();
    assert!(matches!(closed, Some(Event::Closed(reason)) if reason == CLOSED));
}

async fn connected_tunnel(port: u16) -> (Tunnel, mpsc::Receiver<Event>, tempfile::TempDir) {
    let (dir, db) = temp_db();
    trust(&db, port);
    let (tunnel, mut events) = Tunnel::start(password_target(port, Some(PASSWORD)), db);
    let connected = timeout(WAIT, events.recv()).await.unwrap();
    assert!(matches!(connected, Some(Event::Connected)));
    (tunnel, events, dir)
}

async fn echoes(port: u16, text: &[u8]) {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    socket.write_all(text).await.unwrap();
    let mut echoed = vec![0; text.len()];
    timeout(WAIT, socket.read_exact(&mut echoed))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(echoed, text);
}

#[tokio::test]
async fn local_forward_on_ephemeral_port() {
    let (port, _) = serve(&[HOST_KEY_A]).await;
    let (tunnel, _events, _dir) = connected_tunnel(port).await;
    let echo = echo_server().await;

    let tcp = Destination::Tcp("127.0.0.1".into(), echo);
    let local = Local::open(&tunnel, "127.0.0.1", 0, tcp, || {}).unwrap();
    assert_ne!(local.port(), 0);
    echoes(local.port(), b"through an ephemeral port").await;

    let socket = Destination::Socket(format!("/tcp/{echo}"));
    let local = Local::open(&tunnel, "127.0.0.1", 0, socket, || {}).unwrap();
    echoes(local.port(), b"through a socket channel").await;
}

#[tokio::test]
async fn tunnel_exec_feeds_stdin() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("dump.sql"), "-- dump").unwrap();
    let (tunnel, _events, _dir) = connected_tunnel(serve_sftp(root.path()).await).await;

    let stdin = Some(Zeroizing::new(b"pw\n".to_vec()));
    let ran = tunnel
        .exec("cat", stdin, Some(Duration::from_secs(5)))
        .await
        .unwrap();
    assert_eq!((ran.stdout.as_str(), ran.exit_code), ("pw\n", Some(0)));
    let limit = Duration::from_millis(300);
    let hung = tunnel.exec("hang", None, Some(limit)).await;
    assert!(matches!(hung, Err(Error::Timeout(d)) if d == limit));

    let listed = tunnel.sftp().await.unwrap().list("/").await.unwrap();
    let names: Vec<_> = listed.into_iter().map(|entry| entry.name).collect();
    assert_eq!(names, ["dump.sql"], "SFTP on the same connection");
}

#[tokio::test]
async fn jump_host_carries_exec_and_nested_jumps_are_refused() {
    let (jump_port, _) = serve(&[HOST_KEY_A]).await;
    let (inner_port, _) = serve(&[HOST_KEY_A]).await;
    let dir = tempfile::tempdir().unwrap();
    let conn = db::open(&dir.path().join("t.db")).unwrap();
    let vault = Vault::new([5; 32]);
    let input = |name: &str, address: &str, port, jump_host_id| HostInput {
        group_id: None,
        name: name.into(),
        address: address.into(),
        port,
        username: "alice".into(),
        auth_kind: AuthKind::Password,
        key_id: None,
        color: None,
        jump_host_id,
    };
    let bastion = hosts::create(&conn, &input("bastion", "127.0.0.1", jump_port, None)).unwrap();
    // Only the jump host can reach it: its test server connects every tunnel to 127.0.0.1.
    let behind = input(
        "inner",
        "inner.invalid",
        inner_port,
        Some(bastion.id.clone()),
    );
    let inner = hosts::create(&conn, &behind).unwrap();
    let key = decode_secret_key(HOST_KEY_A, None).unwrap();
    known_hosts::remember(&conn, "inner.invalid", inner_port, key.public_key()).unwrap();
    for host in [&bastion, &inner] {
        hosts::set_password(&conn, &vault, &host.id, PASSWORD).unwrap();
    }
    let target = Target::from_host(&conn, &vault, &inner.id).unwrap();
    let db = Arc::new(Mutex::new(conn));
    trust(&db, jump_port);

    let ran = exec(&target, db.clone(), "echo hi", WAIT, None)
        .await
        .unwrap();
    assert_eq!((ran.stdout.as_str(), ran.exit_code), ("hi\n", Some(0)));

    let conn = lock(&db);
    let deeper = input("deeper", "127.0.0.1", 22, Some(inner.id.clone()));
    let refused = hosts::create(&conn, &deeper).unwrap_err();
    assert_eq!(refused.to_string(), hosts::NESTED_JUMP);
    conn.execute(
        "UPDATE hosts SET jump_host_id = ?1 WHERE id = ?2",
        [&inner.id, &bastion.id],
    )
    .unwrap();
    let Err(refused) = Target::from_host(&conn, &vault, &inner.id) else {
        panic!("a jump host with a jump host of its own");
    };
    assert_eq!(refused.to_string(), "nested jump hosts are not supported");
}

#[test]
fn quick_connect_parsing() {
    let parse = |s: &str| Target::parse(s).map(|t| (t.username, t.address, t.port));
    let ok = |user: &str, address: &str, port: u16| (user.into(), address.into(), port);
    assert_eq!(parse("root@10.0.0.5").unwrap(), ok("root", "10.0.0.5", 22));
    assert_eq!(
        parse(" me@db.local:2222 ").unwrap(),
        ok("me", "db.local", 2222)
    );
    assert_eq!(parse("a@b@host:2200").unwrap(), ok("a@b", "host", 2200));
    assert_eq!(parse("u@[::1]:2200").unwrap(), ok("u", "::1", 2200));
    assert_eq!(parse("u@::1").unwrap(), ok("u", "::1", 22));
    for bad in [
        "host",
        "@host",
        "u@",
        "u@host:0",
        "u@host:ssh",
        "u@[::1",
        "u@[::1]x",
    ] {
        assert!(Target::parse(bad).is_err(), "{bad}");
    }
}
