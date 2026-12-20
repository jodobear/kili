use super::*;
#[tokio::test]
async fn stalled_stdout_returns_failure_with_all_results_saved() {
    use std::{
        io::Write,
        os::{fd::OwnedFd, unix::net::UnixStream},
    };
    let first = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let second = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let scratch = Job::new(&first).await;
    let path = scratch.root.join("multi");
    let path = path.to_str().unwrap();
    let urls = [
        format!("ws://{}/", first.local_addr().unwrap()),
        format!("ws://{}/", second.local_addr().unwrap()),
    ];
    let mut child = command(&[
        "schedule",
        "create",
        "--job",
        path,
        "--due",
        "0",
        "--expires",
        "18446744073709551615",
        &urls[0],
        &urls[1],
    ])
    .spawn()
    .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(event().to_string().as_bytes())
        .await
        .unwrap();
    assert!(finish(child).await.status.success());
    let (_reader, mut writer) = UnixStream::pair().unwrap();
    writer.set_nonblocking(true).unwrap();
    loop {
        match writer.write(&[b'x'; 4096]) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(e) => panic!("{e}"),
        }
    }
    writer.set_nonblocking(false).unwrap();
    let mut cmd = command(&[
        "schedule",
        "run",
        "--job",
        path,
        "--allow-id",
        &scratch.id,
        "--timeout-ms",
        "60000",
        &urls[0],
        &urls[1],
    ]);
    cmd.stdout(Stdio::from(OwnedFd::from(writer)));
    let mut child = cmd.spawn().unwrap();
    drop(child.stdin.take());
    let server = async {
        for p in [&first, &second] {
            let (stream, _) = p.accept().await.unwrap();
            let mut ws = accept_async(stream).await.unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(ws.next().await.unwrap().unwrap().to_text().unwrap())
                    .unwrap(),
                json!(["EVENT", event()])
            );
            ws.send(Message::Text(
                json!(["OK", scratch.id, true, "saved"]).to_string().into(),
            ))
            .await
            .unwrap();
            while let Some(Ok(frame)) = ws.next().await {
                if frame.is_close() {
                    break;
                }
            }
        }
    };
    let (status, ()) = timeout(Duration::from_secs(5), async {
        tokio::join!(child.wait(), server)
    })
    .await
    .unwrap();
    assert_eq!(status.unwrap().code(), Some(1));
    let shown = finish(
        command(&["schedule", "show", "--job", path])
            .spawn()
            .unwrap(),
    )
    .await;
    assert!(shown.status.success());
    let row: Value = serde_json::from_slice(&shown.stdout).unwrap();
    assert_eq!(
        row["attempts"],
        json!([{"relay":urls[0],"outcome":"accepted","message":"saved"},{"relay":urls[1],"outcome":"accepted","message":"saved"}])
    );
    let before = fs::read(PathBuf::from(path).join("state.json")).unwrap();
    let again = finish(
        command(&[
            "schedule",
            "run",
            "--job",
            path,
            "--allow-id",
            &scratch.id,
            "--timeout-ms",
            "300",
            &urls[0],
            &urls[1],
        ])
        .spawn()
        .unwrap(),
    )
    .await;
    assert_eq!(again.status.code(), Some(1));
    assert_eq!(
        fs::read(PathBuf::from(path).join("state.json")).unwrap(),
        before
    );
    no_contact(&first).await;
    no_contact(&second).await;
}

#[tokio::test]
async fn help_exposes_complete_ordered_schedule_grant() {
    let out = finish(command(&["schedule", "--help"]).spawn().unwrap()).await;
    assert!(out.status.success());
    let help = std::str::from_utf8(&out.stdout).unwrap();
    assert!(help.contains("schedule run --job PATH --allow-id ID --timeout-ms MS URL [URL ...]\n"));
    assert!(help.contains("Host must independently authorize\n  exact ID and complete ordered destination list for every run after restart."));
    assert!(!help.contains("sole destination"));
    for line in [
        "schedule create --job PATH --due UNIX_SECONDS --expires UNIX_SECONDS URL [URL ...]",
        "schedule show --job PATH",
        "schedule cancel --job PATH",
    ] {
        assert!(
            help.lines()
                .any(|actual| actual.trim().strip_prefix("applecider-cli ") == Some(line))
        );
    }
}
