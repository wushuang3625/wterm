use super::*;
use std::{collections::HashMap, sync::Mutex, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    task::JoinSet,
};

async fn socks_target<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    socket: &mut S,
) -> std::io::Result<(String, u16)> {
    use std::io::ErrorKind::InvalidData;
    if socket.read_u8().await? != 5 {
        return Err(InvalidData.into());
    }
    let mut methods = vec![0; socket.read_u8().await? as usize];
    socket.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        socket.write_all(&[5, 255]).await?;
        return Err(InvalidData.into());
    }
    socket.write_all(&[5, 0]).await?;
    let mut head = [0; 4];
    socket.read_exact(&mut head).await?;
    if head[..3] != [5, 1, 0] {
        socket.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        return Err(InvalidData.into());
    }
    let host = match head[3] {
        1 => std::net::Ipv4Addr::from(socket.read_u32().await?).to_string(),
        4 => std::net::Ipv6Addr::from(socket.read_u128().await?).to_string(),
        3 => {
            let mut buf = vec![0; socket.read_u8().await? as usize];
            socket.read_exact(&mut buf).await?;
            String::from_utf8(buf).map_err(|_| InvalidData)?
        }
        _ => {
            socket.write_all(&[5, 8, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
            return Err(InvalidData.into());
        }
    };
    let port = socket.read_u16().await?;
    if host.is_empty() || port == 0 {
        return Err(InvalidData.into());
    }
    Ok((host, port))
}

struct RemoteLease {
    port: u32,
    routes: ssh::Forwarded,
    handle: std::sync::Arc<russh::client::Handle<ssh::SshHandler>>,
}
impl Drop for RemoteLease {
    fn drop(&mut self) {
        self.routes.lock().unwrap().remove(&self.port);
        let port = self.port;
        let handle = self.handle.clone();
        tokio::spawn(async move {
            let _ = handle.cancel_tcpip_forward("127.0.0.1", port).await;
        });
    }
}

#[derive(Default)]
pub(crate) struct Tunnels(Mutex<HashMap<(String, u16, bool), tokio::task::JoinHandle<()>>>);
impl Tunnels {
    pub fn close(&self, sid: &str) {
        self.0.lock().unwrap().retain(|(id, _, _), task| {
            if id != sid {
                return true;
            }
            task.abort();
            false
        });
    }
}

#[tauri::command]
pub(super) async fn forward_port(
    state: State<'_, AppState>,
    tunnels: State<'_, Tunnels>,
    sid: String,
    mode: String,
    local: u16,
    host: String,
    port: u16,
) -> Result<(), String> {
    forward(&state, &tunnels, sid, mode, local, host, port).await
}

pub(crate) async fn forward(
    state: &AppState,
    tunnels: &Tunnels,
    sid: String,
    mode: String,
    local: u16,
    host: String,
    port: u16,
) -> Result<(), String> {
    if !matches!(mode.as_str(), "local" | "remote" | "dynamic") {
        return Err("无效转发模式".into());
    }
    if local == 0 {
        return Err("本地端口无效".into());
    }
    let remote = mode == "remote";
    let dynamic = mode == "dynamic";
    if host.is_empty() {
        let task = tunnels
            .0
            .lock()
            .unwrap()
            .remove(&(sid, local, remote))
            .ok_or("未找到转发")?;
        task.abort();
        let _ = task.await;
        return Ok(());
    }
    if port == 0 && !dynamic {
        return Err("目标端口无效".into());
    }
    let handle = take_ssh_handle(&state, &sid)?;
    if remote {
        let routes = match state.sessions.lock().unwrap().get(&sid) {
            Some(SessionKind::Ssh { forwarded, .. }) => forwarded.clone(),
            _ => return Err("SSH 会话已关闭".into()),
        };
        let (tx, mut rx) = tokio::sync::mpsc::channel(32);
        {
            let mut map = routes.lock().unwrap();
            if map.contains_key(&(local as u32)) {
                return Err("该远程端口已被使用".into());
            }
            map.insert(local as u32, tx);
        }
        if let Err(e) = handle.tcpip_forward("127.0.0.1", local as u32).await {
            routes.lock().unwrap().remove(&(local as u32));
            return Err(e.to_string());
        }
        let lease = RemoteLease {
            port: local as u32,
            routes,
            handle,
        };
        let task = tokio::spawn(async move {
            let mut clients = JoinSet::new();
            loop {
                tokio::select! {
                    _=clients.join_next(),if !clients.is_empty()=>{},
                    _=tokio::time::sleep(Duration::from_secs(1))=>if lease.handle.is_closed(){break;},
                    msg=rx.recv(),if clients.len()<64=>{
                        let Some((channel,reply))=msg else{break};
                        let host=host.clone();
                        clients.spawn(async move{
                            if let Ok(Ok(mut socket))=tokio::time::timeout(Duration::from_secs(10),tokio::net::TcpStream::connect((host.as_str(),port))).await{
                                reply.accept().await;
                                let _=tokio::io::copy_bidirectional(&mut socket,&mut channel.into_stream()).await;
                            }
                        });
                    }
                }
            }
        });
        tunnels.0.lock().unwrap().insert((sid, local, true), task);
        return Ok(());
    }
    let listener = TcpListener::bind(("127.0.0.1", local))
        .await
        .map_err(|e| e.to_string())?;
    let task = tokio::spawn(async move {
        let mut clients = JoinSet::new();
        loop {
            tokio::select! {
                _ = clients.join_next(), if !clients.is_empty() => {},
                _ = tokio::time::sleep(Duration::from_secs(1)) => if handle.is_closed() { break; },
                result = listener.accept(), if clients.len()<64 => {
                    let Ok((mut socket,addr)) = result else {break};
                    let ssh = handle.clone();
                    let dest = host.clone();
                    clients.spawn(async move {
                        let (dest,port)=if dynamic {
                            let Ok(Ok(target))=tokio::time::timeout(Duration::from_secs(10),socks_target(&mut socket)).await else{return};
                            target
                        } else {(dest,port)};
                        let result=ssh.channel_open_direct_tcpip(dest,port as u32,"127.0.0.1",addr.port() as u32).await;
                        if dynamic && socket.write_all(&[5,if result.is_ok(){0}else{5},0,1,0,0,0,0,0,0]).await.is_err(){return}
                        if let Ok(channel) = result {
                            let _ = tokio::io::copy_bidirectional(&mut socket,&mut channel.into_stream()).await;
                        }
                    });
                }
            }
        }
    });
    tunnels.0.lock().unwrap().insert((sid, local, false), task);
    Ok(())
}

#[tauri::command]
pub(super) async fn server_stats(
    state: State<'_, AppState>,
    sid: String,
) -> Result<String, String> {
    let handle = take_ssh_handle(&state, &sid)?;
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut channel = handle
            .channel_open_session()
            .await
            .map_err(|e| e.to_string())?;
        channel
            .exec(
                true,
                "uptime; free -h; df -h /; ps -eo pid,comm,%cpu,%mem --sort=-%cpu | head -8",
            )
            .await
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        while let Some(msg) = channel.wait().await {
            match msg {
                russh::ChannelMsg::Data { data } | russh::ChannelMsg::ExtendedData { data, .. } => {
                    out.extend_from_slice(&data)
                }
                russh::ChannelMsg::Eof | russh::ChannelMsg::Close => break,
                _ => {}
            }
            if out.len() > 32768 {
                break;
            }
        }
        Ok(String::from_utf8_lossy(&out).into_owned())
    })
    .await
    .map_err(|_| "读取服务器状态超时")?
}

#[tauri::command]
pub(super) async fn latest_release() -> Result<String, String> {
    ai::ensure_tls_provider();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .user_agent("wterm")
        .build()
        .map_err(|e| e.to_string())?;
    let json: serde_json::Value = client
        .get("https://api.github.com/repos/wushuang3625/wterm/releases/latest")
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    json["tag_name"]
        .as_str()
        .map(str::to_string)
        .ok_or("无法读取版本".into())
}

#[tauri::command]
pub(super) async fn copy_directory(
    state: State<'_, AppState>,
    sid: String,
    local: String,
    remote: String,
    upload: bool,
) -> Result<u64, String> {
    let handle = take_ssh_handle(&state, &sid)?;
    let session = state
        .sftp
        .ensure(&sid, handle)
        .await
        .map_err(|e| e.to_string())?;
    copy_tree(session, local.into(), remote, upload)
        .await
        .map_err(|e| format!("{e:#}"))
}

fn valid_name(name: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        !name.is_empty()
            && !name.contains(['/', '\\', ':', '\0'])
            && !name.ends_with(['.', ' '])
            && name != ".."
            && name != ".",
        "非法目录项 {name:?}"
    );
    Ok(())
}

async fn copy_tree(
    session: std::sync::Arc<russh_sftp::client::SftpSession>,
    local: std::path::PathBuf,
    remote: String,
    upload: bool,
) -> anyhow::Result<u64> {
    if upload {
        anyhow::ensure!(
            tokio::fs::symlink_metadata(&local).await?.is_dir(),
            "请选择普通目录"
        );
    } else {
        anyhow::ensure!(
            session.symlink_metadata(&remote).await?.is_dir(),
            "请选择普通目录"
        );
    }
    let mut todo = vec![(local, remote, 0)];
    let mut count = 0;
    let (_tx, rx) = tokio::sync::watch::channel(transfers::Control::Running);
    while let Some((dir, path, depth)) = todo.pop() {
        anyhow::ensure!(depth < 128, "超过最大目录深度");
        if upload {
            session.create_dir(&path).await?;
            let mut entries = tokio::fs::read_dir(&dir).await?;
            while let Some(entry) = entries.next_entry().await? {
                let ty = entry.file_type().await?;
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("不支持非 UTF-8 文件名"))?;
                valid_name(&name)?;
                let next = format!("{path}/{name}");
                if ty.is_dir() {
                    todo.push((entry.path(), next, depth + 1));
                } else if ty.is_file() {
                    sftp::transfer(
                        &session,
                        "upload",
                        entry
                            .path()
                            .to_str()
                            .ok_or_else(|| anyhow::anyhow!("无效路径"))?,
                        &next,
                        false,
                        rx.clone(),
                        |_, _, _| {},
                    )
                    .await?;
                    count += 1;
                }
            }
        } else {
            tokio::fs::create_dir(&dir).await?;
            for entry in sftp::list(&session, &path).await? {
                if entry.is_symlink || entry.name == "." || entry.name == ".." {
                    continue;
                }
                valid_name(&entry.name)?;
                let dest = dir.join(&entry.name);
                let next = format!("{path}/{}", entry.name);
                if entry.is_dir {
                    todo.push((dest, next, depth + 1));
                } else if session.symlink_metadata(&next).await?.is_regular() {
                    sftp::transfer(
                        &session,
                        "download",
                        dest.to_str().ok_or_else(|| anyhow::anyhow!("无效路径"))?,
                        &next,
                        false,
                        rx.clone(),
                        |_, _, _| {},
                    )
                    .await?;
                    count += 1;
                }
            }
        }
    }
    Ok(count)
}

pub(super) fn updater_key() -> Option<&'static str> {
    option_env!("WTERM_UPDATER_PUBKEY").filter(|key| !key.trim().is_empty())
}

#[tauri::command]
pub(super) async fn signed_update(
    app: tauri::AppHandle,
    version: Option<String>,
) -> Result<Option<String>, String> {
    use tauri_plugin_updater::UpdaterExt;
    let Some(key) = updater_key() else {
        return Ok(None);
    };
    ai::ensure_tls_provider();
    let endpoint = "https://github.com/wushuang3625/wterm/releases/latest/download/latest.json"
        .parse()
        .map_err(|_| "更新地址无效")?;
    let updater = app
        .updater_builder()
        .pubkey(key)
        .endpoints(vec![endpoint])
        .map_err(|e| e.to_string())?
        .build()
        .map_err(|e| e.to_string())?;
    let Some(update) = updater.check().await.map_err(|e| e.to_string())? else {
        return Ok(Some(String::new()));
    };
    if let Some(expected) = version {
        if expected != update.version {
            return Err("发布版本已变化，请重新检查".into());
        }
        update
            .download_and_install(|_, _| {}, || {})
            .await
            .map_err(|e| e.to_string())?;
        app.restart();
    }
    Ok(Some(update.version))
}

#[cfg(test)]
mod tests {
    #[test]
    fn directory_entries_are_single_components() {
        for name in [
            ".", "..", "../file", "a\\file", "C:foo", "file.", "", "file ",
        ] {
            assert!(super::valid_name(name).is_err());
        }
        assert!(super::valid_name("生产日志.txt").is_ok());
    }
}
