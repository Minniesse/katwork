//! Real Docker scenarios, run by scripts/smoke.sh in CI. Each test owns its project and volumes.
use eventsource_stream::Eventsource;
use futures::StreamExt;
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output, Stdio},
    time::Duration,
};
use uuid::Uuid;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// The program and its arguments, never the environment: a `Command`'s Debug form prints the
/// variables it carries, such as `KATWORK_DEMO_PASSWORD`, into CI logs.
fn describe(command: &Command) -> String {
    std::iter::once(command.get_program())
        .chain(command.get_args())
        .map(|part| part.to_string_lossy())
        .collect::<Vec<_>>()
        .join(" ")
}
/// `timeout -k` exits 124 when it stopped its command and 137 when it had to force-kill it.
fn hung(command: &Command, code: i32) -> String {
    format!(
        "command hung and was stopped (exit {code}): {}",
        describe(command)
    )
}
fn output(command: &mut Command) -> Output {
    let result = command
        .output()
        .unwrap_or_else(|error| panic!("start {}: {error}", describe(command)));
    // A forced kill takes `timeout` down with its command, so that case is a signal, not a code.
    let code = result
        .status
        .code()
        .or_else(|| std::os::unix::process::ExitStatusExt::signal(&result.status).map(|n| 128 + n));
    if let Some(code @ (124 | 137)) = code {
        panic!("{}", hung(command, code));
    }
    result
}
#[test]
fn a_command_that_ignores_term_is_force_killed_and_fails_the_test() {
    // Without `-k` this would wait for the 30 s sleep, because `timeout` only sends TERM.
    let failure = std::panic::catch_unwind(|| {
        output(Command::new("timeout").args(["-k", "1", "1", "sh", "-c", "trap '' TERM; sleep 30"]))
    })
    .expect_err("a command stopped by timeout fails the test");
    let message = failure.downcast_ref::<String>().unwrap();
    assert!(
        message.contains("exit 137") && message.contains("sleep 30"),
        "{message}"
    );
}
#[test]
fn a_hung_command_message_names_the_command_but_not_its_environment() {
    let mut command = Command::new("timeout");
    command
        .args(["-k", "10", "30", "docker", "compose", "up"])
        .env("KATWORK_DEMO_PASSWORD", "fake-password-1b2c3d");
    for code in [124, 137] {
        let message = hung(&command, code);
        assert!(message.contains("docker compose up"), "{message}");
        assert!(!message.contains("fake-password-1b2c3d"), "{message}");
    }
}
fn checked(command: &mut Command) -> String {
    let result = output(command);
    assert!(
        result.status.success(),
        "command failed: {}: {}",
        describe(command),
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}
/// One `docker` command, bounded by `timeout`: a daemon that never answers fails the test with
/// the command that hung instead of waiting out the caller's own deadline.
fn docker_status(args: &[&str]) -> (bool, String, String) {
    let result = output(
        Command::new("timeout")
            .args(["-k", "10", "30", "docker"])
            .args(args)
            .stdin(Stdio::null()),
    );
    (
        result.status.success(),
        String::from_utf8_lossy(&result.stdout).trim().to_owned(),
        String::from_utf8_lossy(&result.stderr).trim().to_owned(),
    )
}
fn docker(args: &[&str]) -> String {
    let (ok, out, err) = docker_status(args);
    assert!(ok, "docker {} failed: {err}", args.join(" "));
    out
}
/// The harness client: no proxy, and a total deadline (body included) for ordinary requests.
fn http_client() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(180))
}

/// A hang guard, not a speed check: the wait ends on the job's own terminal event, and a host
/// starved of disk or CPU can take minutes to run a job that takes seconds when idle (#210).
const TERMINAL_GUARD: Duration = Duration::from_secs(900);

/// Sends the event stream `request` and reads it until the terminal `katwork.job_status` of
/// `job`, and checks it is `answered`.
async fn terminal_status(request: reqwest::RequestBuilder, job: &str) {
    // The client's total timeout covers the body too; this request overrides it, or it would
    // end the stream before the guard does.
    let response = request.timeout(TERMINAL_GUARD).send().await.unwrap();
    assert_eq!(response.status(), 200);
    let mut stream = response.bytes_stream().eventsource();
    tokio::time::timeout(TERMINAL_GUARD, async {
        while let Some(event) = stream.next().await {
            let event: Value = serde_json::from_str(&event.unwrap().data).unwrap();
            if event["name"] == "katwork.job_status"
                && event["value"]["jobId"] == job
                && !event["value"]["status"].is_null()
            {
                assert_eq!(event["value"]["status"], "answered");
                return;
            }
        }
        panic!("SSE closed before terminal status");
    })
    .await
    .expect("terminal job event");
}

/// #210: a job on a loaded host answers late. The harness client and `terminal_status` read a
/// real SSE response whose terminal event comes 400 s after the first one (time is paused).
#[tokio::test(start_paused = true)]
async fn terminal_status_outlasts_a_job_slowed_by_a_loaded_host() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(socket.read_u8().await.unwrap());
        }
        let status = |status: Value| {
            let event = json!({"name":"katwork.job_status","value":{"jobId":"j","status":status}});
            format!("data: {event}\n\n")
        };
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
            )
            .await
            .unwrap();
        socket
            .write_all(status(Value::Null).as_bytes())
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_secs(400)).await;
        socket
            .write_all(status("answered".into()).as_bytes())
            .await
            .unwrap();
    });
    let client = http_client().build().unwrap();
    terminal_status(client.get(format!("http://{address}/events")), "j").await;
    server.await.unwrap();
}

struct Stack {
    dir: PathBuf,
    project: String,
    files: String,
    password: String,
    image: String,
    https: bool,
    /// First three octets of the edge subnet: unique per stack, so parallel stacks on one Docker
    /// host never ask for the same fixed pool.
    edge: String,
    demo: bool,
    endpoint: String,
    client: reqwest::Client,
    cookie: String,
    database: String,
}
impl Stack {
    fn new(https: bool) -> Self {
        Self::build(https, true)
    }
    /// Keeps the production fsync settings; for the backup and restore tests.
    fn durable() -> Self {
        Self::build(false, false)
    }
    fn build(https: bool, fast_postgres: bool) -> Self {
        let prefix = std::env::var("COMPOSE_PROJECT_NAME").unwrap_or_else(|_| "smoke".into());
        let id = Uuid::now_v7();
        let project = format!("{prefix}-{id}");
        // 10.200-255.x.0/29, from the random tail of the id: outside Docker's default pools
        // (172.17-31 and 192.168), where a fixed 172.31.250.0/29 can overlap a network the
        // daemon already made for another job.
        let tail = id.as_bytes();
        let edge = format!("10.{}.{}", 200 + tail[14] % 56, tail[15]);
        let dir = std::env::temp_dir().join(&project);
        fs::create_dir(&dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        }
        checked(
            Command::new("sh")
                .arg("scripts/init-env.sh")
                .current_dir(ROOT)
                .env("KATWORK_ENV_FILE", dir.join(".env")),
        );
        fs::create_dir(dir.join("backups")).unwrap();
        fs::create_dir(dir.join("backups-demo")).unwrap();
        let ports = if https {
            "  katwork:\n    ports: !reset []\n  caddy:\n    ports: !override [\"127.0.0.1::443\", \"127.0.0.1::80\"]\n"
        } else {
            "  katwork:\n    ports: !override [\"127.0.0.1::3000\"]\n"
        };
        let postgres = if fast_postgres {
            "  postgres:\n    command: [postgres, -c, fsync=off, -c, synchronous_commit=off, -c, full_page_writes=off]\n"
        } else {
            ""
        };
        fs::write(dir.join("test.yml"), format!("services:\n{ports}{postgres}  backup:\n    volumes:\n      - {}:/backups\n  restore-files:\n    volumes:\n      - {}:/backups:ro\n  restore:\n    image: postgres:17\n    networks: [backend]\n    environment:\n      POSTGRES_PASSWORD: ${{POSTGRES_PASSWORD}}\n    volumes:\n      - {}:/backups:ro\n", dir.join("backups").display(), dir.join("backups").display(), dir.join("backups").display())).unwrap();
        let mut files = format!("{ROOT}/docker-compose.yml:{ROOT}/docker-compose.smoke.yml");
        if https {
            files.push_str(&format!(":{ROOT}/docker-compose.https.yml"));
        }
        files.push_str(&format!(":{}", dir.join("test.yml").display()));
        Self {
            dir,
            project,
            files,
            password: Uuid::now_v7().to_string(),
            image: std::env::var("KATWORK_IMAGE").unwrap_or_else(|_| "katwork-smoke:local".into()),
            https,
            edge,
            demo: false,
            endpoint: String::new(),
            client: reqwest::Client::new(),
            cookie: String::new(),
            database: "katwork".into(),
        }
    }
    fn compose(&self) -> Command {
        self.compose_within(30)
    }
    /// Stop `docker compose` after `seconds`, with ten more seconds before a forced kill.
    fn compose_within(&self, seconds: u64) -> Command {
        let mut cmd = Command::new("timeout");
        cmd.current_dir(ROOT)
            .args([
                "-k",
                "10",
                &seconds.to_string(),
                "docker",
                "compose",
                "--project-name",
                &self.project,
                "--env-file",
            ])
            .arg(self.dir.join(".env"))
            .env("COMPOSE_FILE", &self.files)
            .env("KATWORK_IMAGE", &self.image)
            .env("KATWORK_DEMO_PASSWORD", &self.password)
            .env("KATWORK_PUBLIC_URL", "http://localhost:3000")
            .env("KATWORK_HTTPS_HOST", "localhost")
            .env("KATWORK_EDGE_PREFIX", &self.edge)
            .env(
                "KATWORK_ALLOW_DEMO_ON_HTTPS",
                if self.https { "1" } else { "" },
            );
        for name in [
            "DATABASE_URL",
            "KATWORK_SECRET",
            "POSTGRES_PASSWORD",
            "COMPOSE_PROFILES",
            "KATWORK_SMOKE_HOLD_ONCE",
        ] {
            cmd.env_remove(name);
        }
        cmd
    }
    fn run(&self, args: &[&str]) -> String {
        let seconds = match args.first() {
            Some(&("up" | "down" | "stop")) => 300,
            _ if args.contains(&"seed-demo") => 120,
            _ => 30,
        };
        checked(self.compose_within(seconds).args(args))
    }
    fn copy_dump_to_postgres(&self, archive: &str) {
        let backup = self.dir.join("backups").join(archive);
        // Allow two minutes for Docker on a busy disk, then one second per 64 KiB transferred.
        let seconds = 120 + backup.metadata().unwrap().len().div_ceil(64 * 1024);
        let staged = self.dir.join("restore.dump");
        checked(
            self.compose_within(seconds)
                .args(["cp", &format!("backup:/backups/{archive}")])
                .arg(&staged),
        );
        checked(
            self.compose_within(seconds)
                .arg("cp")
                .arg(staged)
                .arg("postgres:/tmp/restore.dump"),
        );
    }
    fn sql(&self, sql: &str) -> String {
        self.run(&[
            "exec",
            "-T",
            "postgres",
            "psql",
            "-X",
            "-v",
            "ON_ERROR_STOP=1",
            "-U",
            "katwork",
            "-d",
            &self.database,
            "-Atc",
            sql,
        ])
        .trim()
        .into()
    }
    fn public_url(&self) -> &str {
        if self.https {
            "https://localhost"
        } else if self.demo {
            "http://localhost:3001"
        } else {
            "http://localhost:3000"
        }
    }
    async fn start(&mut self) {
        // Use the documented Linux ownership setup, without world-writable test folders.
        for folder in ["backups", "backups-demo"] {
            checked(
                Command::new("sudo")
                    .args(["-n", "install", "-d", "-o", "0", "-g", "0", "-m", "0755"])
                    .arg(self.dir.join(folder)),
            );
        }
        self.run(&["up", "-d", "--no-build", "katwork"]);
        self.connect().await;
    }
    async fn connect(&mut self) {
        let (service, port) = if self.https {
            self.run(&["up", "-d", "--no-build", "caddy"]);
            ("caddy", "443")
        } else if self.demo {
            self.run(&["up", "-d", "--no-build", "demo-proxy"]);
            ("demo-proxy", "3000")
        } else {
            ("katwork", "3000")
        };
        // Right after a restart the container has no published port until it is up again.
        let mut address = String::new();
        let mut last = String::new();
        let found = tokio::time::timeout(Duration::from_secs(120), async {
            loop {
                let result = output(self.compose().args(["port", service, port]));
                address = String::from_utf8_lossy(&result.stdout).trim().to_owned();
                if result.status.success() && !address.is_empty() {
                    break;
                }
                last = String::from_utf8_lossy(&result.stderr).into_owned();
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        })
        .await;
        assert!(found.is_ok(), "{service} publishes {port}: {last}");
        let port = address.rsplit(':').next().unwrap();
        self.endpoint = format!(
            "{}://localhost:{port}",
            if self.https { "https" } else { "http" }
        );
        let mut builder = http_client();
        if self.https {
            // Connect to the assigned port while keeping TLS, Host and HTTP/2 authority canonical.
            builder = builder.resolve("localhost", address.parse().unwrap());
            let root = self.dir.join("root.crt");
            poll(|| {
                output(
                    self.compose()
                        .args(["cp", "caddy:/data/caddy/pki/authorities/local/root.crt"])
                        .arg(&root),
                )
                .status
                .success()
            })
            .await;
            builder = builder.add_root_certificate(
                reqwest::Certificate::from_pem(&fs::read(root).unwrap()).unwrap(),
            );
        }
        self.client = builder.build().unwrap();
        let mut last = String::new();
        let ready = tokio::time::timeout(Duration::from_secs(90), async {
            loop {
                match self.request("GET", "/healthz").send().await {
                    Ok(response) if response.status().is_success() => break,
                    Ok(response) => last = format!("health status {}", response.status()),
                    Err(error) => last = format!("{error:?}"),
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        })
        .await;
        assert!(ready.is_ok(), "healthz becomes ready: {last}");
    }
    fn request(&self, method: &str, path: &str) -> reqwest::RequestBuilder {
        let endpoint = if self.https {
            self.public_url()
        } else {
            &self.endpoint
        };
        self.client
            .request(method.parse().unwrap(), format!("{endpoint}{path}"))
            .header("Host", self.public_url().split_once("://").unwrap().1)
            .header("Origin", self.public_url())
            .header("Cookie", &self.cookie)
    }
    async fn json(&self, method: &str, path: &str, body: Value) -> Value {
        let response = self
            .request(method, path)
            .header("Content-Type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .unwrap();
        assert!(
            response.status().is_success(),
            "{path}: {}",
            response.status()
        );
        serde_json::from_slice(&response.bytes().await.unwrap()).unwrap()
    }
    async fn seed_login(&mut self) {
        self.run(&["exec", "-T", "katwork", "/app/katwork-server", "seed-demo"]);
        let response = self
            .request("POST", "/api/auth/login")
            .header("Content-Type", "application/json")
            .body(json!({"email":"demo@katwork.local","password":self.password}).to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let cookie = response.headers()["set-cookie"].to_str().unwrap();
        assert_eq!(cookie.contains("; Secure"), self.https);
        self.cookie = cookie.split(';').next().unwrap().into();
    }
    async fn thread(&self) -> String {
        let workspace = self.sql("SELECT id FROM workspaces WHERE name='เดโม'");
        let space = self.sql(&format!(
            "SELECT id FROM spaces WHERE workspace_id='{workspace}' LIMIT 1"
        ));
        let team = self.sql(&format!(
            "SELECT id FROM teams WHERE space_id='{space}' LIMIT 1"
        ));
        let path = format!("/api/workspaces/{workspace}/threads");
        let thread = self
            .json(
                "POST",
                &path,
                json!({"space_id":space,"team_id":team,"title":"Compose smoke"}),
            )
            .await;
        format!("{path}/{}", thread["id"].as_str().unwrap())
    }
    async fn post(&self, thread: &str) -> String {
        self.json(
            "POST",
            &format!("{thread}/messages"),
            json!({"body":"สวัสดี ช่วยแนะนำทีมหน่อย", "client_msg_id":Uuid::now_v7().to_string()}),
        )
        .await["job_id"]
            .as_str()
            .unwrap()
            .into()
    }
    async fn answered(&self, thread: &str, job: &str) {
        terminal_status(
            self.request("GET", &format!("{thread}/events?after=0")),
            job,
        )
        .await;
        let messages = self
            .json("GET", &format!("{thread}/messages"), Value::Null)
            .await;
        let replies: Vec<_> = messages["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["job_id"] == job && m["author"]["kind"] == "kat")
            .collect();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["synthetic"], true);
        assert!(replies[0]["body"].as_str().unwrap().contains("สวัสดี"));
    }
    /// Kills the server process. `docker kill` also stops the restart policy from bringing the
    /// container back, so the caller restarts it with `up -d`. Two switches, active only on the
    /// value `1`, simulate a loaded host so a change can be shown red before its fix (#249):
    /// `KATWORK_TEST_STALL_BEFORE_KILL` delays the kill past the old 20 s hold, and
    /// `KATWORK_TEST_KILL_LANDS_LATE` makes the kill land after the caller's next step would run.
    /// Returns the delayed kill's process under that switch; the caller checks it succeeded.
    async fn kill_katwork(&self) -> (String, Option<std::process::Child>) {
        const STALL: Duration = Duration::from_secs(25);
        let plant = |name: &str| std::env::var(name).is_ok_and(|value| value == "1");
        let id = self.run(&["ps", "-q", "katwork"]).trim().to_owned();
        if plant("KATWORK_TEST_STALL_BEFORE_KILL") {
            tokio::time::sleep(STALL).await;
        }
        // The same container id throughout, so a target that already stopped is an error.
        let late = plant("KATWORK_TEST_KILL_LANDS_LATE").then(|| {
            Command::new("sh")
                .args([
                    "-c",
                    &format!("sleep 0.3; timeout -k 10 30 docker kill {id}"),
                ])
                .stdout(Stdio::null())
                .spawn()
                .unwrap()
        });
        if late.is_none() {
            docker(&["kill", &id]);
        }
        // `docker kill` returns once the container is marked stopped, but `compose up -d` lists
        // containers from a view the daemon saves a moment later (#249: the list still said
        // running, so `up -d` started nothing and nothing restarts a killed container).
        // `docker inspect` takes the container's lock, which the daemon holds until that view is
        // saved, so once it reports false the list agrees.
        let mut late = late;
        poll(|| {
            if let Some(status) = late
                .as_mut()
                .and_then(|delayed| delayed.try_wait().unwrap())
            {
                assert!(
                    status.success(),
                    "the delayed `docker kill {id}` failed (exit {:?}; 124 or 137 means it hung)",
                    status.code()
                );
            }
            docker(&["inspect", "--format", "{{.State.Running}}", &id]) == "false"
        })
        .await;
        (id, late)
    }
    /// The server holds the first model call of its first run for 110 s unless it is killed
    /// first (the fixed 20 s hold let a slow harness see the job answer first, #249). A harness
    /// slower than 110 s sees the job answer before the kill, and the recovery-count assertion
    /// fails: the test goes red, it cannot pass falsely.
    fn hold_first_run_until_killed(&self) {
        let settings = self.dir.join(".env");
        let mut env = fs::read_to_string(&settings).unwrap();
        env.push_str("\nKATWORK_SMOKE_HOLD_ONCE=/tmp/katwork-held-once\n");
        fs::write(settings, env).unwrap();
    }
    /// Once the server has created its hold marker, the model call is held: a kill now always
    /// lands on the held call, so a recovery run follows it.
    fn held_marker_exists(&self) -> Result<(), String> {
        let id = self.run(&["ps", "-q", "katwork"]);
        // The image has no shell, so `docker cp` reads the marker. An absent marker is retried;
        // on expiry `poll` shows this stderr.
        let (ok, _, error) =
            docker_status(&["cp", &format!("{}:/tmp/katwork-held-once", id.trim()), "-"]);
        ok.then_some(()).ok_or(error)
    }
    fn effective_smoke(&self) {
        let env = self.server_env();
        for setting in [
            "KATWORK_SMOKE_HOLD_SECS=20",
            "KATWORK_DEMO=1",
            "RUST_LOG=debug,rig=trace",
            "OPENAI_API_KEY=",
            "ANTHROPIC_API_KEY=",
            "KATWORK_LOCAL_BASE_URL=",
            "KATWORK_LOCAL_MODEL=",
        ] {
            assert!(
                env.iter().any(|v| v == setting),
                "missing smoke setting {setting}"
            );
        }
    }
    fn server_env(&self) -> Vec<String> {
        let id = self.run(&["ps", "-q", "katwork"]);
        let inspect: Value = serde_json::from_str(&docker(&["inspect", id.trim()])).unwrap();
        let env = inspect[0]["Config"]["Env"].as_array().unwrap();
        env.iter().map(|v| v.as_str().unwrap().to_owned()).collect()
    }
}
impl Drop for Stack {
    fn drop(&mut self) {
        // Cleanup never panics (a drop that is unwinding would abort the test process): a failure
        // is reported on stderr with the project name.
        let report = |what: &str, command: &mut Command| match command.output() {
            Ok(result) if result.status.success() => Some(result),
            Ok(result) => {
                eprintln!(
                    "cleanup of {}: {what} exited {:?}: {}",
                    self.project,
                    result.status.code(),
                    String::from_utf8_lossy(&result.stderr)
                );
                None
            }
            Err(error) => {
                eprintln!("cleanup of {}: {what} did not start: {error}", self.project);
                None
            }
        };
        if std::thread::panicking()
            && let Some(logs) = report(
                "compose logs",
                self.compose().args(["logs", "--no-color", "--tail", "40"]),
            )
        {
            eprintln!(
                "Compose diagnostics: {}",
                String::from_utf8_lossy(&logs.stdout)
            );
        }
        report(
            "compose down",
            self.compose_within(300)
                .args(["down", "-v", "--remove-orphans"]),
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let Ok(owner) = fs::metadata(&self.dir) else {
                return;
            };
            for folder in ["backups", "backups-demo"] {
                let path = self.dir.join(folder);
                if fs::metadata(&path).is_ok_and(|m| m.uid() != owner.uid()) {
                    report(
                        "chown",
                        Command::new("sudo")
                            .args(["-n", "chown", &format!("{}:{}", owner.uid(), owner.gid())])
                            .arg(path),
                    );
                }
            }
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}
/// What a `poll` check returns: a flag, or `Err` with why it is not ready yet (shown on expiry).
trait Ready {
    fn check(self) -> Result<(), String>;
}
impl Ready for bool {
    fn check(self) -> Result<(), String> {
        self.then_some(())
            .ok_or_else(|| "condition still false".into())
    }
}
impl Ready for Result<(), String> {
    fn check(self) -> Result<(), String> {
        self
    }
}
async fn poll<R: Ready>(mut ready: impl FnMut() -> R) {
    let mut last = String::new();
    let seen = tokio::time::timeout(Duration::from_secs(120), async {
        while let Err(why) = ready().check() {
            last = why;
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    })
    .await;
    assert!(seen.is_ok(), "observed state before timeout; last: {last}");
}

// The image's first-start server listens only on its socket and then stops; a socket
// `pg_isready` passes against it, so `backup` ran before the real server was up (#70).
#[test]
fn postgres_healthcheck_checks_tcp() {
    let compose = fs::read_to_string(format!("{ROOT}/docker-compose.yml")).unwrap();
    let check = compose
        .lines()
        .find(|line| line.contains("pg_isready"))
        .expect("postgres healthcheck runs pg_isready");
    assert!(
        check.contains("-h 127.0.0.1"),
        "socket-only healthcheck: {check}"
    );
}

#[test]
#[ignore = "Docker Compose CLI; run scripts/smoke.sh"]
fn https_edge_defaults_without_a_prefix() {
    let stack = Stack::new(true);
    let config: Value = serde_json::from_str(&checked(
        stack
            .compose()
            .env(
                "COMPOSE_FILE",
                format!("{ROOT}/docker-compose.yml:{ROOT}/docker-compose.https.yml"),
            )
            .env("KATWORK_SECRET", "x")
            .env("POSTGRES_PASSWORD", "x")
            .env_remove("KATWORK_EDGE_PREFIX")
            .args(["config", "--format", "json"]),
    ))
    .unwrap();
    let app = &config["services"]["katwork"];
    assert_eq!(
        config["networks"]["edge"]["ipam"]["config"][0]["subnet"],
        "172.31.250.0/29"
    );
    assert_eq!(
        config["services"]["caddy"]["networks"]["edge"]["ipv4_address"],
        "172.31.250.2"
    );
    assert_eq!(app["networks"]["edge"]["ipv4_address"], "172.31.250.3");
    assert_eq!(
        app["environment"]["KATWORK_TRUSTED_PROXIES"],
        "172.31.250.2"
    );
}

#[test]
#[ignore = "Docker Compose CLI; run scripts/smoke.sh"]
fn first_run_and_profile_configuration() {
    checked(
        Command::new("sh")
            .arg("scripts/tests/init-env.sh")
            .current_dir(ROOT),
    );
    let stack = Stack::new(false);
    let missing = output(
        Command::new("docker")
            .current_dir(ROOT)
            .args(["compose", "--env-file", "/dev/null", "config", "-q"])
            .env("COMPOSE_FILE", "docker-compose.yml")
            .env("DATABASE_URL", "postgres://localhost/fixture")
            .env("POSTGRES_PASSWORD", Uuid::now_v7().to_string())
            .env_remove("KATWORK_SECRET"),
    );
    assert!(!missing.status.success());
    let error = String::from_utf8_lossy(&missing.stderr);
    assert!(error.contains("KATWORK_SECRET") && error.contains("scripts/init-env.sh"));
    for variable in ["DATABASE_URL", "POSTGRES_PASSWORD", "KATWORK_SECRET"] {
        let missing = output(stack.compose().env(variable, "").args(["config", "-q"]));
        assert!(!missing.status.success());
        let error = String::from_utf8_lossy(&missing.stderr);
        assert!(error.contains(variable) && error.contains("scripts/init-env.sh"));
    }
    for overrides in [
        vec![],
        vec!["smoke"],
        vec!["https"],
        vec!["demo"],
        vec!["smoke", "https"],
        vec!["demo", "https"],
        vec!["smoke", "demo"],
        vec!["smoke", "demo", "https"],
    ] {
        let files = std::iter::once(format!("{ROOT}/docker-compose.yml"))
            .chain(
                overrides
                    .iter()
                    .map(|name| format!("{ROOT}/docker-compose.{name}.yml")),
            )
            .collect::<Vec<_>>()
            .join(":");
        checked(
            stack
                .compose()
                .env("COMPOSE_FILE", &files)
                .env("KATWORK_HTTPS_HOST", "smoke.example")
                .args(["config", "-q"]),
        );
        let config: Value = serde_json::from_str(&checked(
            stack
                .compose()
                .env("COMPOSE_FILE", files)
                .env("CARGO_FEATURES", "smoke-fixtures")
                .env("KATWORK_HTTPS_HOST", "smoke.example")
                .args(["--profile", "restore", "config", "--format", "json"]),
        ))
        .unwrap();
        let app = &config["services"]["katwork"];
        assert_eq!(app["restart"], "unless-stopped");
        assert_eq!(config["services"]["postgres"]["restart"], "unless-stopped");
        assert_eq!(
            app["build"]["target"],
            if overrides.contains(&"smoke") {
                "smoke"
            } else {
                "release"
            }
        );
        if !overrides.contains(&"smoke") {
            assert!(app["build"]["args"].is_null());
        }
        assert_eq!(
            app["healthcheck"]["test"],
            json!(["CMD", "/app/katwork-server", "healthcheck"])
        );
        assert!(
            config["services"]["backup"]["environment"]["DATABASE_URL"]
                == config["services"]["migrate"]["environment"]["DATABASE_URL"],
            "backup and migrate must share DATABASE_URL"
        );
        let backup_volumes = config["services"]["backup"]["volumes"].as_array().unwrap();
        let archive_mount = backup_volumes
            .iter()
            .find(|v| v["target"] == "/backups")
            .unwrap();
        let folder = if overrides.contains(&"demo") {
            "backups-demo"
        } else {
            "backups"
        };
        assert_eq!(
            archive_mount["source"],
            fs::canonicalize(ROOT)
                .unwrap()
                .join(folder)
                .to_str()
                .unwrap()
        );
        // Uploaded and written files live on the artifacts volume in every profile, and .env
        // cannot move them off it.
        assert!(
            app["volumes"].as_array().unwrap().iter().any(|v| {
                v["type"] == "volume"
                    && v["source"] == "artifacts"
                    && v["target"] == "/var/lib/katwork/artifacts"
            }),
            "katwork must mount the artifacts volume: {overrides:?}"
        );
        assert!(config["volumes"]["artifacts"].is_object());
        assert_eq!(
            app["environment"]["KATWORK_ARTIFACT_DIR"],
            "/var/lib/katwork/artifacts"
        );
        // Every backup copies the files too, reading the volume and nothing more.
        let backup = &config["services"]["backup"];
        assert!(
            backup_volumes.iter().any(|v| v["source"] == "artifacts"
                && v["target"] == "/var/lib/katwork/artifacts"
                && v["read_only"] == true),
            "the backup reads the artifacts volume: {overrides:?}"
        );
        assert_eq!(backup["cap_drop"], json!(["ALL"]));
        assert_eq!(backup["cap_add"], json!(["DAC_READ_SEARCH"]));
        // The restore service runs only by hand, offline, from the same backup folder.
        let restore = &config["services"]["restore-files"];
        assert_eq!(restore["profiles"], json!(["restore"]));
        assert_eq!(restore["network_mode"], "none");
        assert_eq!(restore["cap_drop"], json!(["ALL"]));
        assert_eq!(
            restore["cap_add"],
            json!(["CHOWN", "DAC_OVERRIDE", "FOWNER"])
        );
        let restore_volumes = restore["volumes"].as_array().unwrap();
        assert!(restore_volumes.iter().any(|v| v["source"] == "artifacts"
            && v["target"] == "/var/lib/katwork/artifacts"
            && v["read_only"] != true));
        let restore_archive = restore_volumes
            .iter()
            .find(|v| v["target"] == "/backups")
            .unwrap();
        assert_eq!(restore_archive["source"], archive_mount["source"]);
        assert_eq!(restore_archive["read_only"], true);
        assert_eq!(config["networks"]["backend"]["internal"], true);
        assert_eq!(
            config["services"]["postgres"]["networks"]
                .as_object()
                .unwrap()
                .len(),
            1
        );
        assert!(config["services"]["postgres"]["ports"].is_null());
        if overrides.contains(&"https") {
            assert_eq!(
                config["services"]["caddy"]["depends_on"]["katwork"]["condition"],
                "service_healthy"
            );
            assert_eq!(
                app["networks"]["edge"]["ipv4_address"],
                format!("{}.3", stack.edge)
            );
            assert_eq!(
                app["environment"]["KATWORK_TRUSTED_PROXIES"],
                format!("{}.2", stack.edge)
            );
            assert_eq!(
                config["services"]["caddy"]["networks"]["edge"]["ipv4_address"],
                app["environment"]["KATWORK_TRUSTED_PROXIES"]
            );
            assert_eq!(
                config["networks"]["edge"]["ipam"]["config"][0]["subnet"],
                format!("{}.0/29", stack.edge)
            );
            assert_eq!(
                app["environment"]["KATWORK_PUBLIC_URL"],
                "https://smoke.example"
            );
            assert!(app["ports"].is_null() || app["ports"] == json!([]));
            for (source, target) in [("caddy_data", "/data"), ("caddy_config", "/config")] {
                assert!(
                    config["services"]["caddy"]["volumes"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|v| v["source"] == source && v["target"] == target)
                );
            }
        }
        if overrides.contains(&"demo") {
            assert_eq!(
                config["services"]["demo-proxy"]["cap_add"],
                json!(["NET_BIND_SERVICE"])
            );
            assert!(app["ports"].is_null() || app["ports"] == json!([]));
            for network in app["networks"].as_object().unwrap().keys() {
                assert_eq!(config["networks"][network]["internal"], true);
            }
            assert!(
                config["services"]["demo-proxy"]["networks"]
                    .as_object()
                    .unwrap()
                    .contains_key("default")
            );
            assert_eq!(
                config["services"]["demo-proxy"]["ports"][0]["published"],
                "3001"
            );
            assert_eq!(app["environment"]["KATWORK_DEMO"], "1");
            assert_eq!(
                config["services"]["migrate"]["environment"]["KATWORK_DEMO"],
                "1"
            );
            for name in [
                "OPENAI_API_KEY",
                "ANTHROPIC_API_KEY",
                "KATWORK_LOCAL_BASE_URL",
                "KATWORK_LOCAL_MODEL",
                "SMTP_HOST",
            ] {
                assert!(app["environment"][name] == "", "demo must clear {name}");
            }
        }
    }
}

#[tokio::test]
#[ignore = "Docker daemon; run scripts/smoke.sh"]
async fn thai_demo_stream_is_synthetic_and_dependency_logs_are_blocked() {
    let mut stack = Stack::new(false);
    stack.start().await;
    stack.effective_smoke();
    stack.seed_login().await;
    let html = stack.request("GET", "/").send().await.unwrap();
    assert_eq!(html.headers()["cache-control"], "no-store");
    let thread = stack.thread().await;
    let job = stack.post(&thread).await;
    stack.answered(&thread, &job).await;
    let logs = stack.run(&["logs", "--no-color", "katwork"]);
    assert!(logs.contains("smoke_fixture_started"));
    assert!(!logs.contains("smoke_dependency_probe"));
    assert!(
        !logs
            .lines()
            .any(|line| line.contains(" rig::") || line.contains(" rig_core::"))
    );
}

#[tokio::test]
#[ignore = "Docker daemon; run scripts/smoke.sh"]
async fn offline_demo_uses_synthetic_provider_with_host_keys_cleared() {
    let mut stack = Stack::new(false);
    stack.demo = true;
    let settings = stack.dir.join(".env");
    let mut env = fs::read_to_string(&settings).unwrap();
    env.push_str(&format!("\nOPENAI_API_KEY={}\nANTHROPIC_API_KEY={}\nKATWORK_LOCAL_BASE_URL=http://model.invalid/v1\nKATWORK_LOCAL_MODEL=fixture\nSMTP_HOST=mail.invalid\n", Uuid::now_v7(), Uuid::now_v7()));
    fs::write(settings, env).unwrap();

    let override_path = format!(":{}", stack.dir.join("test.yml").display());
    stack.files = stack.files.replace(
        &override_path,
        &format!(":{ROOT}/docker-compose.demo.yml{override_path}"),
    );
    let overrides = stack.dir.join("test.yml");
    let mut config = fs::read_to_string(&overrides).unwrap().replace("  katwork:\n    ports: !override [\"127.0.0.1::3000\"]", "  katwork:\n    ports: !reset []\n  demo-proxy:\n    ports: !override [\"127.0.0.1::3000\"]");
    config = config.replace(
        stack.dir.join("backups").to_str().unwrap(),
        stack.dir.join("backups-demo").to_str().unwrap(),
    );
    config.push_str("  egress-target:\n    image: postgres:17\n    networks: [default]\n    environment:\n      POSTGRES_HOST_AUTH_METHOD: trust\n");
    fs::write(overrides, config).unwrap();
    stack.start().await;
    stack.seed_login().await;
    let id = stack.run(&["ps", "-q", "katwork"]);
    let inspect: Value = serde_json::from_str(&checked(
        Command::new("docker").args(["inspect", id.trim()]),
    ))
    .unwrap();
    let env = inspect[0]["Config"]["Env"].as_array().unwrap();
    for setting in [
        "OPENAI_API_KEY=",
        "ANTHROPIC_API_KEY=",
        "KATWORK_LOCAL_BASE_URL=",
        "KATWORK_LOCAL_MODEL=",
        "SMTP_HOST=",
    ] {
        assert!(
            env.iter().any(|value| value == setting),
            "demo must clear {setting}"
        );
    }
    stack.run(&["up", "-d", "egress-target"]);
    let target = stack.run(&["ps", "-q", "egress-target"]);
    let target_ip = checked(Command::new("docker").args([
        "inspect",
        "--format",
        "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}",
        target.trim(),
    ]));
    let proxy = stack.run(&["ps", "-q", "demo-proxy"]);
    let can_connect = |container: &str| {
        output(Command::new("docker").args([
            "run",
            "--rm",
            "--network",
            &format!("container:{}", container.trim()),
            "postgres:17",
            "pg_isready",
            "-h",
            target_ip.trim(),
            "-t",
            "3",
        ]))
        .status
        .success()
    };
    // A reachable TCP listener outside backend rules out an unavailable internet test target.
    poll(|| can_connect(&proxy)).await;
    assert!(
        !can_connect(&id),
        "the app network namespace must have no outbound route"
    );
    let thread = stack.thread().await;
    let job = stack.post(&thread).await;
    stack.answered(&thread, &job).await;
    let before = fs::read_dir(stack.dir.join("backups-demo"))
        .unwrap()
        .count();
    stack.run(&["down"]);
    stack.start().await;
    assert_eq!(fs::read_dir(stack.dir.join("backups")).unwrap().count(), 0);
    let archives: Vec<_> = fs::read_dir(stack.dir.join("backups-demo"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    // Starting the publishing proxy can rerun completed backup dependencies too.
    assert!(archives.len() > before);
    for archive in archives {
        let archive = archive.to_str().unwrap();
        assert!(archive.starts_with("katwork-katwork-"));
        let Some(stem) = archive.strip_suffix(".dump") else {
            assert!(archive.ends_with(".files"), "{archive}");
            continue;
        };
        assert!(
            stack
                .dir
                .join("backups-demo")
                .join(format!("{stem}.files"))
                .is_dir()
        );
    }
}

#[tokio::test]
#[ignore = "Docker daemon; run scripts/smoke.sh"]
async fn restart_smoke_posts_one_reply() {
    let mut stack = Stack::new(false);
    stack.hold_first_run_until_killed();
    stack.start().await;
    assert!(
        stack
            .server_env()
            .iter()
            .any(|v| v == "KATWORK_SMOKE_HOLD_ONCE=/tmp/katwork-held-once"),
        "the server was not given its one-shot hold"
    );
    stack.seed_login().await;
    let thread = stack.thread().await;
    let job = stack.post(&thread).await;
    poll(|| if stack.sql(&format!("SELECT count(*) FROM tasks t JOIN runs r ON r.task_id=t.id WHERE t.job_id='{job}' AND t.state='leased' AND r.state='running'")) == "1" {
        stack.held_marker_exists()
    } else {
        Err("the job's run is not recorded as running yet".into())
    })
    .await;
    let (stopped, late_kill) = stack.kill_katwork().await;
    // No recreate: a new container would lose the marker, and the recovery run would be held.
    stack.run(&["up", "-d", "--no-build", "--no-recreate", "katwork"]);
    assert_eq!(
        stack.run(&["ps", "-q", "katwork"]).trim(),
        stopped,
        "the restart recreated the container"
    );
    stack.connect().await;
    stack.effective_smoke();
    stack.answered(&thread, &job).await;
    assert_eq!(
        stack.sql(&format!(
            "SELECT count(*) FROM runs WHERE job_id='{job}' AND kind='recovery'"
        )),
        "1"
    );
    for name in ["katwork.decision", "katwork.job_status"] {
        let terminal = if name == "katwork.job_status" {
            " AND payload->'value'->>'status' IS NOT NULL"
        } else {
            ""
        };
        assert_eq!(stack.sql(&format!("SELECT count(*) FROM events WHERE payload->>'name'='{name}' AND payload->'value'->>'jobId'='{job}'{terminal}")), "1");
    }
    assert_eq!(
        stack.sql(&format!("SELECT status FROM jobs WHERE id='{job}'")),
        "answered"
    );
    if let Some(kill) = late_kill {
        assert!(kill.wait_with_output().unwrap().status.success());
    }
}

#[tokio::test]
#[ignore = "Docker daemon; run scripts/smoke.sh"]
async fn wedged_pool_restarts_the_container() {
    let mut stack = Stack::new(false);
    // Only this stack wedges: the switches go in its own .env, which Compose interpolates.
    let settings = stack.dir.join(".env");
    let mut env = fs::read_to_string(&settings).unwrap();
    env.push_str(
        "\nKATWORK_SMOKE_DOC_CALL_TIMEOUT_MS=200\nKATWORK_SMOKE_WEDGE_ONCE=/tmp/katwork-wedged\n",
    );
    fs::write(settings, env).unwrap();
    stack.start().await;
    let id = stack.run(&["ps", "-q", "katwork"]);
    let restarts = || {
        checked(Command::new("docker").args([
            "inspect",
            "--format",
            "{{.RestartCount}}",
            id.trim(),
        ]))
        .trim()
        .to_owned()
    };
    tokio::time::timeout(Duration::from_secs(60), async {
        while restarts() != "1" {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    })
    .await
    .expect("the watchdog restarted katwork within 60 s");
    stack.connect().await;
    let logs = stack.run(&["logs", "--no-color", "katwork"]);
    assert_eq!(
        logs.lines()
            .filter(|line| line.contains("doc_pool_wedged_exit"))
            .count(),
        1,
        "{logs}"
    );
    let health = stack.request("GET", "/healthz").send().await.unwrap();
    assert_eq!(health.status(), 200);
    // The marker survives the restart, so the new process does not wedge again.
    assert_eq!(restarts(), "1");
}

#[tokio::test]
#[ignore = "Docker daemon; run scripts/smoke.sh"]
async fn backup_archive_restores_seeded_data() {
    let mut stack = Stack::durable();
    stack.start().await;
    assert_eq!(fs::read_dir(stack.dir.join("backups")).unwrap().count(), 0);
    stack.seed_login().await;
    let versions = stack.sql("SELECT version FROM _sqlx_migrations ORDER BY version");
    stack.run(&["stop", "katwork"]);
    stack.run(&[
        "exec",
        "-T",
        "postgres",
        "psql",
        "-U",
        "katwork",
        "-d",
        "postgres",
        "-v",
        "ON_ERROR_STOP=1",
        "-c",
        "ALTER DATABASE katwork RENAME TO seeded",
    ]);
    stack.run(&[
        "exec", "-T", "postgres", "createdb", "-U", "katwork", "-O", "katwork", "katwork",
    ]);
    assert_eq!(
        stack.sql("SELECT to_regclass('public._sqlx_migrations') IS NULL"),
        "t"
    );
    let settings = stack.dir.join(".env");
    fs::write(
        &settings,
        fs::read_to_string(&settings)
            .unwrap()
            .replace("/katwork\n", "/seeded\n"),
    )
    .unwrap();
    stack.database = "seeded".into();
    stack.start().await;
    let archives: Vec<_> = fs::read_dir(stack.dir.join("backups"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".dump"))
        .collect();
    assert_eq!(archives.len(), 1);
    let archive = archives[0].as_str();
    assert!(archive.starts_with("katwork-seeded-"));
    // The files are backed up with the database, under the same name.
    assert!(
        stack
            .dir
            .join("backups")
            .join(archive.replace(".dump", ".files"))
            .is_dir()
    );
    stack.run(&["up", "-d", "restore"]);
    // Over TCP: the image's first-start server listens only on the socket and stops after
    // init, so a socket check can pass just before the socket disappears.
    poll(|| {
        output(stack.compose().args([
            "exec",
            "-T",
            "restore",
            "pg_isready",
            "-h",
            "127.0.0.1",
            "-U",
            "postgres",
        ]))
        .status
        .success()
    })
    .await;
    stack.run(&[
        "exec",
        "-T",
        "restore",
        "createuser",
        "-U",
        "postgres",
        "katwork",
    ]);
    stack.run(&[
        "exec", "-T", "restore", "createdb", "-U", "postgres", "-O", "katwork", "katwork",
    ]);
    stack.run(&[
        "exec",
        "-T",
        "restore",
        "pg_restore",
        "--exit-on-error",
        "--no-owner",
        "-U",
        "katwork",
        "--dbname",
        "katwork",
        &format!("/backups/{archive}"),
    ]);
    let restored = |sql| {
        stack
            .run(&[
                "exec",
                "-T",
                "restore",
                "psql",
                "-X",
                "-v",
                "ON_ERROR_STOP=1",
                "-U",
                "katwork",
                "-d",
                "katwork",
                "-Atc",
                sql,
            ])
            .trim()
            .to_owned()
    };
    assert_eq!(
        restored("SELECT count(*) FROM users WHERE email='demo@katwork.local'"),
        "1"
    );
    assert_eq!(
        restored("SELECT version FROM _sqlx_migrations ORDER BY version"),
        versions
    );
    // Exercise the documented bundled-Postgres restore commands without replacing live data.
    stack.run(&["stop", "katwork"]);
    stack.run(&[
        "exec", "-T", "postgres", "createdb", "-U", "katwork", "-O", "katwork", "restored",
    ]);
    stack.copy_dump_to_postgres(archive);
    stack.run(&[
        "exec",
        "-T",
        "postgres",
        "pg_restore",
        "--exit-on-error",
        "--no-owner",
        "-U",
        "katwork",
        "-d",
        "restored",
        "/tmp/restore.dump",
    ]);
    stack.database = "restored".into();
    assert_eq!(
        stack.sql("SELECT count(*) FROM users WHERE email='demo@katwork.local'"),
        "1"
    );
}

/// The `.files` folders in `backups/`, oldest first.
fn files_backups(stack: &Stack) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(stack.dir.join("backups"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".files"))
        .collect();
    names.sort();
    names
}

/// A root-owned backup file, read the way an operator does.
fn sudo(args: &[&str]) -> Vec<u8> {
    let result = output(Command::new("sudo").arg("-n").args(args));
    assert!(
        result.status.success(),
        "sudo {args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

#[tokio::test]
#[ignore = "Docker daemon; run scripts/smoke.sh"]
async fn files_are_backed_up_with_the_database_and_restored() {
    let mut stack = Stack::durable();
    stack.start().await;
    stack.seed_login().await;
    let workspace = stack.sql("SELECT id FROM workspaces WHERE name='เดโม'");
    let space = stack.sql(&format!(
        "SELECT id FROM spaces WHERE workspace_id='{workspace}' LIMIT 1"
    ));
    let bytes = b"Backed up with the database.\n";
    let response = stack
        .request(
            "POST",
            &format!("/api/workspaces/{workspace}/spaces/{space}/files?name=backup.txt"),
        )
        .header("Content-Type", "application/octet-stream")
        .body(bytes.to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 201);
    let file: Value = serde_json::from_slice(&response.bytes().await.unwrap()).unwrap();
    let sha = file["latest"]["sha256"].as_str().unwrap().to_owned();
    let stored = format!("{workspace}/sha256/{}/{}/{sha}", &sha[..2], &sha[2..4]);
    let content = format!(
        "/api/workspaces/{workspace}/files/{}/versions/1/content",
        file["id"].as_str().unwrap()
    );
    // A start backs up the database, then the files, as a pair of the same name.
    stack.run(&["stop", "katwork"]);
    stack.start().await;
    let first = files_backups(&stack);
    assert_eq!(first.len(), 1);
    let backups = stack.dir.join("backups");
    assert!(backups.join(first[0].replace(".files", ".dump")).is_file());
    let copy = backups.join(&first[0]).join(&stored);
    assert_eq!(sudo(&["cat", copy.to_str().unwrap()]), bytes);
    // The next backup links the unchanged file rather than copying it again.
    stack.run(&["stop", "katwork"]);
    stack.start().await;
    let both = files_backups(&stack);
    assert_eq!(both.len(), 2);
    let inode = |backup: &str| {
        sudo(&[
            "stat",
            "-c",
            "%i",
            backups.join(backup).join(&stored).to_str().unwrap(),
        ])
    };
    assert_eq!(inode(&both[0]), inode(&both[1]));
    // The files volume is lost; the files backup taken with the database brings it back.
    stack.run(&["down"]);
    checked(Command::new("docker").args(["volume", "rm", &format!("{}_artifacts", stack.project)]));
    let restored = stack.run(&["run", "--rm", "-T", "restore-files", &first[0]]);
    assert!(restored.contains(&first[0]), "{restored}");
    stack.start().await;
    let response = stack.request("GET", &content).send().await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.bytes().await.unwrap().as_ref(), bytes);
}

#[tokio::test]
#[ignore = "Docker daemon; run scripts/smoke.sh"]
async fn backup_failure_blocks_migrate() {
    let mut stack = Stack::durable();
    stack.start().await;
    stack.seed_login().await;
    stack.run(&["down"]);
    checked(
        Command::new("sudo")
            .args(["-n", "chown", "65534"])
            .arg(stack.dir.join("backups")),
    );
    assert!(
        !output(
            stack
                .compose_within(300)
                .args(["up", "-d", "--no-build", "katwork"])
        )
        .status
        .success()
    );
    let logs = stack.run(&["logs", "--no-color", "backup"]);
    assert!(logs.contains("Cannot write backup folder /backups"));
    assert!(logs.contains("sudo chown 0 FOLDER && sudo chmod 0755 FOLDER"));
    assert!(
        stack
            .run(&["ps", "--status", "running", "-q", "migrate", "katwork"])
            .trim()
            .is_empty()
    );
    stack.start().await;
    stack.run(&["down"]);
    let failure = stack.dir.join("failure.yml");
    fs::write(
        &failure,
        "services:\n  backup:\n    entrypoint: [sh, -c, 'exit 1']\n",
    )
    .unwrap();
    let original = stack.files.clone();
    stack.files.push_str(&format!(":{}", failure.display()));
    assert!(
        !output(
            stack
                .compose_within(300)
                .args(["up", "-d", "--no-build", "katwork"])
        )
        .status
        .success()
    );
    let id = stack.run(&["ps", "-aq", "backup"]);
    assert_eq!(
        checked(Command::new("docker").args([
            "inspect",
            "--format",
            "{{.State.ExitCode}}",
            id.trim()
        ]))
        .trim(),
        "1"
    );
    for service in ["migrate", "katwork"] {
        let id = stack.run(&["ps", "-aq", service]);
        if !id.trim().is_empty() {
            assert_eq!(
                checked(Command::new("docker").args([
                    "inspect",
                    "--format",
                    "{{.State.Status}}",
                    id.trim()
                ]))
                .trim(),
                "created"
            );
        }
    }
    stack.files = original;
    stack.start().await;
    assert_eq!(
        stack.sql("SELECT count(*) FROM users WHERE email='demo@katwork.local'"),
        "1"
    );
}

#[tokio::test]
#[ignore = "Docker daemon; run scripts/smoke.sh"]
async fn https_profile_survives_caddy_restart() {
    let mut stack = Stack::new(true);
    stack.start().await;
    let health = stack.request("GET", "/healthz").send().await.unwrap();
    assert_eq!(health.version(), reqwest::Version::HTTP_2);
    assert_eq!(
        health.headers()["strict-transport-security"],
        "max-age=31536000"
    );
    let http = stack.run(&["port", "caddy", "80"]);
    let redirect = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
        .get(format!("http://{}/healthz", http.trim()))
        .header("Host", "localhost")
        .send()
        .await
        .unwrap();
    assert_eq!(redirect.status(), 308);
    assert_eq!(redirect.headers()["location"], "https://localhost/healthz");
    stack.seed_login().await;
    let thread = stack.thread().await;
    let job = stack.post(&thread).await;
    // The deadline includes headers: a proxy buffering the whole response must fail too.
    let first = tokio::time::timeout(Duration::from_secs(1), async {
        let response = stack
            .request("GET", &format!("{thread}/events?after=0"))
            .header("Accept-Encoding", "gzip, br")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert!(response.headers().get("content-encoding").is_none());
        response
            .bytes_stream()
            .eventsource()
            .next()
            .await
            .unwrap()
            .unwrap()
    })
    .await
    .expect("unbuffered SSE");
    let event: Value = serde_json::from_str(&first.data).unwrap();
    assert!(event["type"].is_string());
    stack.answered(&thread, &job).await;
    let fingerprint = |stack: &Stack| {
        let port = stack.endpoint.rsplit(':').next().unwrap();
        let certificate = checked(
            Command::new("openssl")
                .args([
                    "s_client",
                    "-connect",
                    &format!("localhost:{port}"),
                    "-servername",
                    "localhost",
                    "-showcerts",
                ])
                .stdin(std::process::Stdio::null()),
        );
        use sha2::{Digest, Sha256};
        let start = certificate.find("-----BEGIN CERTIFICATE-----").unwrap();
        let end = certificate[start..]
            .find("-----END CERTIFICATE-----")
            .unwrap()
            + start;
        use base64::Engine;
        let encoded: String = certificate[start..end].lines().skip(1).collect();
        let der = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .unwrap();
        Sha256::digest(der).to_vec()
    };
    let before = fingerprint(&stack);
    let old_id = stack.run(&["ps", "-q", "caddy"]);
    stack.run(&["down"]);
    stack.start().await;
    assert_ne!(stack.run(&["ps", "-q", "caddy"]), old_id);
    assert_eq!(fingerprint(&stack), before);
}

#[tokio::test]
#[ignore = "Previous release image; run upgrade CI job"]
async fn upgrade_from_previous_release() {
    let Ok(previous) = std::env::var("KATWORK_PREVIOUS_IMAGE") else {
        eprintln!("SKIP upgrade_from_previous_release: no previous release image");
        return;
    };
    let mut stack = Stack::new(false);
    let current = std::mem::replace(&mut stack.image, previous);
    stack.start().await;
    stack.seed_login().await;
    let user = stack.sql("SELECT id FROM users WHERE email='demo@katwork.local'");
    stack.run(&["down"]);
    stack.image = current;
    stack.start().await;
    assert_eq!(
        stack.sql("SELECT id FROM users WHERE email='demo@katwork.local'"),
        user
    );
    assert!(
        fs::read_dir(stack.dir.join("backups")).unwrap().any(|e| e
            .unwrap()
            .path()
            .extension()
            .is_some_and(|x| x == "dump"))
    );
    stack.seed_login().await;
    let thread = stack.thread().await;
    let job = stack.post(&thread).await;
    stack.answered(&thread, &job).await;
}
