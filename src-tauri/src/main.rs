// Pas de console noire en version finale
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, WebviewUrl, WebviewWindowBuilder};

const DATA_FILE: &str = "dashboard.json";
const BACKUP_DIR: &str = "backups";
const BACKUPS_KEPT: usize = 30;

fn data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

/// Écrit d'abord dans un fichier temporaire puis le renomme : jamais de fichier à moitié écrit.
fn write_atomic(path: &Path, data: &str) -> Result<(), String> {
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, data).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

fn is_valid_json(s: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(s).map(|v| v.is_object()).unwrap_or(false)
}

/// Premier lancement : reprend la sauvegarde la plus récente du dossier Téléchargements
/// (les fichiers dashboard-*.json créés par la version navigateur).
fn latest_download_backup(app: &AppHandle) -> Option<(PathBuf, String)> {
    let dl = app.path().download_dir().ok()?;
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(dl)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_lowercase();
            if name.starts_with("dashboard") && name.ends_with(".json") {
                Some((e.metadata().ok()?.modified().ok()?, e.path()))
            } else {
                None
            }
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().find_map(|(_, p)| {
        let s = fs::read_to_string(&p).ok()?;
        // un autre fichier « dashboard….json » (Grafana…) ne doit pas être pris pour une sauvegarde
        let ours = serde_json::from_str::<serde_json::Value>(&s).is_ok_and(|v| v["tasks"].is_array());
        ours.then_some((p, s))
    })
}

/// Données au démarrage + nom du fichier repris si c'est une migration.
fn initial_state(app: &AppHandle) -> (Option<String>, Option<String>) {
    let Ok(dir) = data_dir(app) else { return (None, None) };
    let file = dir.join(DATA_FILE);
    if let Ok(s) = fs::read_to_string(&file) {
        if is_valid_json(&s) {
            return (Some(s), None);
        }
    }
    if !file.exists() {
        if let Some((p, s)) = latest_download_backup(app) {
            let _ = write_atomic(&file, &s);
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
            return (Some(s), name);
        }
    }
    (None, None)
}

#[tauri::command]
fn save_state(app: AppHandle, data: String) -> Result<(), String> {
    if !is_valid_json(&data) {
        return Err("données invalides".into());
    }
    write_atomic(&data_dir(&app)?.join(DATA_FILE), &data)
}

/// Copie du jour dans backups/, on garde les 30 plus récentes.
#[tauri::command]
fn backup_now(app: AppHandle, day: String) -> Result<(), String> {
    if !day.chars().all(|c| c.is_ascii_digit() || c == '-') {
        return Err("date invalide".into());
    }
    let dir = data_dir(&app)?;
    let src = dir.join(DATA_FILE);
    if !src.exists() {
        return Ok(());
    }
    let bdir = dir.join(BACKUP_DIR);
    fs::create_dir_all(&bdir).map_err(|e| e.to_string())?;
    fs::copy(&src, bdir.join(format!("dashboard-{day}.json"))).map_err(|e| e.to_string())?;

    let mut olds: Vec<PathBuf> = fs::read_dir(&bdir)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    olds.sort();
    let extra = olds.len().saturating_sub(BACKUPS_KEPT);
    for p in olds.into_iter().take(extra) {
        let _ = fs::remove_file(p);
    }
    Ok(())
}

#[tauri::command]
fn open_data_dir(app: AppHandle) -> Result<(), String> {
    let dir = data_dir(&app)?;
    std::process::Command::new("explorer").arg(dir).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

// ---------- Serveur maison ----------
// Réglages lus dans server.json (dossier des données de l'appli), jamais dans le code :
// (écrits par la fenêtre « Mon serveur » de l'appli ; "enabled": false = pas de serveur, tout est masqué)
// { "name": "mon-serveur", "host": "user@192.168.x.x", "port": 22 }
const SERVER_FILE: &str = "server.json";

struct ServerConf {
    name: String,
    host: String,
    port: Option<u16>,
}

fn server_conf(app: &AppHandle) -> Result<ServerConf, String> {
    let path = data_dir(app)?.join(SERVER_FILE);
    let raw = fs::read_to_string(&path).map_err(|_| "serveur non configuré".to_string())?;
    let v: serde_json::Value = serde_json::from_str(&raw).map_err(|e| format!("{SERVER_FILE} invalide : {e}"))?;
    if v["enabled"] == false {
        return Err("serveur désactivé".into());
    }
    let txt = |k: &str, def: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or(def).to_string();
    let host = txt("host", "");
    if host.is_empty() || host.starts_with('-') || host.contains(char::is_whitespace) {
        return Err(format!("« host » manquant ou invalide dans {SERVER_FILE}"));
    }
    Ok(ServerConf {
        name: txt("name", "Serveur"),
        host,
        port: v["port"].as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p != 0),
    })
}

/// Valeur entre apostrophes pour le shell distant.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Script lu par `sh -s` sur le serveur : une info par ligne, au format clé=valeur. Lecture seule.
const STATUS_SCRIPT: &str = r#"
echo "up=$(cut -d. -f1 /proc/uptime)"
echo "load=$(cut -d' ' -f1 /proc/loadavg)"
echo "cpus=$(grep -c ^processor /proc/cpuinfo)"
awk '/MemTotal/{t=$2} /MemAvailable/{a=$2} END{printf "mem=%d/%d\n", (t-a)/1024, t/1024}' /proc/meminfo
df -P / | awk 'NR==2{print "disk="$5}'
# vrais disques (pas /boot ni les systèmes virtuels) : point de montage | taille | utilisé | libre, en octets
df -P -B1 -l -x tmpfs -x devtmpfs -x squashfs -x overlay -x efivarfs -x vfat 2>/dev/null | awk 'NR>1 && $2 >= 5000000000 {print "dk="$6"|"$2"|"$3"|"$4}'
for b in /sys/class/power_supply/BAT*; do [ -e "$b" ] && echo "bat=$(cat $b/capacity)" && echo "batst=$(cat $b/status)" && echo "chg=$(cat $b/charge_now 2>/dev/null || cat $b/energy_now 2>/dev/null)" && break; done
for a in /sys/class/power_supply/A*; do [ -e "$a/online" ] && echo "ac=$(cat $a/online)" && break; done
for z in /sys/class/thermal/thermal_zone*; do [ "$(cat $z/type)" = x86_pkg_temp ] && echo "temp=$(( $(cat $z/temp) / 1000 ))"; done
true
"#;

fn run_ssh(conf: &ServerConf, full: bool) -> Result<String, String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut cmd = Command::new("ssh");
    cmd.args(port_args(conf.port)).args([
        "-o", "BatchMode=yes",
        "-o", "ConnectTimeout=4",
        "-o", "ServerAliveInterval=3",
        "-o", "ServerAliveCountMax=2",
        &conf.host, "sh", "-s",
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW : pas de console qui clignote
    }
    let mut child = cmd.spawn().map_err(|e| format!("ssh introuvable : {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let script = format!(
            "FULL={}\n{}",
            u8::from(full),
            STATUS_SCRIPT
        );
        stdin.write_all(script.as_bytes()).map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        // Nom à afficher, ajouté devant la réponse du serveur
        let head = format!("name={}\n", conf.name);
        Ok(head + &String::from_utf8_lossy(&out.stdout))
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() { "injoignable".into() } else { err })
    }
}

#[tauri::command]
async fn server_status(app: AppHandle, full: bool) -> Result<String, String> {
    let conf = server_conf(&app)?;
    tauri::async_runtime::spawn_blocking(move || run_ssh(&conf, full)).await.map_err(|e| e.to_string())?
}

/// `-p 2222` seulement si un port est choisi : sinon ~/.ssh/config garde la main.
fn port_args(port: Option<u16>) -> Vec<String> {
    port.map(|p| vec!["-p".into(), p.to_string()]).unwrap_or_default()
}

// ---------- Réglage du serveur depuis l'appli ----------
/// « utilisateur@adresse » (ou un alias de ~/.ssh/config), sans rien qui puisse passer pour une option.
fn check_host(host: &str) -> Result<(), String> {
    let ok = |s: &str| !s.is_empty() && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    let good = match host.split_once('@') {
        Some((user, addr)) => ok(user) && ok(addr),
        None => ok(host),
    };
    if good { Ok(()) } else { Err("utilisateur ou adresse invalide".into()) }
}

/// Réglages actuels pour l'interface : null si rien n'a encore été choisi.
#[tauri::command]
fn server_config(app: AppHandle) -> Result<serde_json::Value, String> {
    match fs::read_to_string(data_dir(&app)?.join(SERVER_FILE)) {
        Ok(raw) => serde_json::from_str(&raw).map_err(|e| format!("{SERVER_FILE} invalide : {e}")),
        Err(_) => Ok(serde_json::Value::Null),
    }
}

/// Enregistre les champs donnés ; les autres sont gardés.
#[tauri::command]
fn server_save(app: AppHandle, conf: serde_json::Map<String, serde_json::Value>) -> Result<(), String> {
    if conf.get("enabled") != Some(&false.into()) {
        check_host(conf.get("host").and_then(|h| h.as_str()).unwrap_or(""))?;
    }
    let mut all = match server_config(app.clone()) {
        Ok(serde_json::Value::Object(m)) => m,
        _ => Default::default(),
    };
    all.extend(conf);
    let txt = serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?;
    write_atomic(&data_dir(&app)?.join(SERVER_FILE), &txt)
}

/// Essai de connexion : nom et système de la machine. Ne modifie rien sur le serveur.
#[tauri::command]
async fn server_test(host: String, port: Option<u16>) -> Result<String, String> {
    check_host(&host)?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut cmd = Command::new("ssh");
        cmd.args(port_args(port)).args([
            "-o", "BatchMode=yes",
            "-o", "ConnectTimeout=6",
            // première connexion : on retient la clé du serveur ; si elle change ensuite, ssh refuse
            "-o", "StrictHostKeyChecking=accept-new",
            &host,
            "echo host=$(uname -n); echo os=$(uname -s)",
        ])
        .stdin(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let out = cmd.output().map_err(|e| format!("ssh introuvable : {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            let e = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(if e.is_empty() { "le serveur ne répond pas".into() } else { e })
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Clé publique SSH de ce PC ; créée si besoin, une clé existante n'est jamais remplacée.
fn public_key(home: &Path) -> Result<String, String> {
    let dir = home.join(".ssh");
    let names = ["id_ed25519", "id_ecdsa", "id_rsa"];
    if !names.iter().any(|n| dir.join(n).exists()) {
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let mut cmd = Command::new("ssh-keygen");
        cmd.args(["-q", "-t", "ed25519", "-N", "", "-C", "dashboard", "-f"]).arg(dir.join(names[0])).stdin(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let out = cmd.output().map_err(|e| format!("ssh-keygen introuvable : {e}"))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
    }
    let key = names
        .iter()
        .filter(|n| dir.join(n).exists())
        .find_map(|n| fs::read_to_string(dir.join(format!("{n}.pub"))).ok())
        .ok_or("clé publique introuvable dans le dossier .ssh")?;
    let key = key.trim().to_string();
    if key.is_empty() || key.contains(['\n', '\r', '"']) { Err("clé publique illisible".into()) } else { Ok(key) }
}

/// Commande distante qui ajoute la clé à authorized_keys, une seule fois.
fn authorize_script(key: &str) -> String {
    let (key, file) = (sh_quote(key), "~/.ssh/authorized_keys");
    let script = format!(
        "umask 077; mkdir -p ~/.ssh && touch {file} && {{ grep -qxF {key} {file} || printf '\\n%s\\n' {key} >> {file}; }}"
    );
    format!("sh -c {}", sh_quote(&script))
}

/// Ajoute la clé de ce PC sur le serveur. ssh s'ouvre dans sa propre fenêtre et y demande le mot de passe :
/// l'appli ne le voit jamais.
#[tauri::command]
async fn server_authorize(app: AppHandle, host: String, port: Option<u16>) -> Result<(), String> {
    check_host(&host)?;
    let home = app.path().home_dir().map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        let remote = authorize_script(&public_key(&home)?);
        // L'appli n'a pas de console : cmd relie ssh à la nouvelle fenêtre (CONIN$ / CONOUT$), sinon le mot de passe
        // n'est jamais demandé. La commande passe par une variable : rien n'y est interprété par cmd.
        let mut cmd = Command::new("cmd");
        cmd.env("DASH_TARGET", format!("{} {host}", port_args(port).join(" "))).env("DASH_REMOTE", remote);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.raw_arg(concat!(
                r#"/d /s /c "title Autoriser ce PC& ssh -o ConnectTimeout=10 -o StrictHostKeyChecking=accept-new "#,
                r#"%DASH_TARGET% "%DASH_REMOTE%" <CONIN$ >CONOUT$ 2>&1 || (pause >CONOUT$ <CONIN$ & exit 1)""#
            ));
            cmd.creation_flags(0x0000_0010); // CREATE_NEW_CONSOLE
        }
        let st = cmd.status().map_err(|e| e.to_string())?;
        if st.success() { Ok(()) } else { Err("mot de passe refusé, ou fenêtre fermée".into()) }
    })
    .await
    .map_err(|e| e.to_string())?
}

// ---------- Transferts de fichiers avec le serveur (par SSH) ----------
// Envoi : l'interface lit les fichiers par morceaux et les pousse dans `cat > fichier.part` sur le serveur,
// puis renomme une fois complet. Récupération : `cat fichier` vers Téléchargements, sans jamais écraser.
// Aucune suppression côté serveur.
static XFER_ID: AtomicU32 = AtomicU32::new(1);

#[derive(Default)]
struct Xfers {
    up: Mutex<HashMap<u32, (Child, Option<ChildStdin>, String)>>,
    down: Mutex<HashMap<u32, Child>>,
}

fn ssh_remote(conf: &ServerConf, remote: &str) -> Command {
    let mut cmd = Command::new("ssh");
    cmd.args(port_args(conf.port)).args([
        "-o", "BatchMode=yes",
        "-o", "ConnectTimeout=5",
        "-o", "ServerAliveInterval=5",
        "-o", "ServerAliveCountMax=3",
        &conf.host, remote,
    ]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

fn remote_path_ok(p: &str) -> Result<(), String> {
    if p.is_empty() || p.len() > 4096 || p.contains(['\n', '\r', '\0']) {
        Err("chemin invalide".into())
    } else {
        Ok(())
    }
}

fn ssh_output(conf: &ServerConf, remote: &str) -> Result<String, String> {
    let out = ssh_remote(conf, remote).stdin(Stdio::null()).output().map_err(|e| format!("ssh introuvable : {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let e = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if e.is_empty() { "le serveur ne répond pas".into() } else { e })
    }
}

/// Contenu d'un dossier du serveur : type, taille, date, nom (une ligne par élément).
#[tauri::command]
async fn remote_ls(app: AppHandle, path: String) -> Result<String, String> {
    let conf = server_conf(&app)?;
    let cd = if path.is_empty() {
        "cd".to_string()
    } else {
        remote_path_ok(&path)?;
        format!("cd -- {} 2>/dev/null || cd", sh_quote(&path))
    };
    let script = format!(
        "{cd}; echo \"@pwd $(pwd)\"; echo \"@home $HOME\"; echo \"@free $(df -P -B1 . | awk 'NR==2{{print $4}}')\"; \
         find . -mindepth 1 -maxdepth 1 -printf '%Y\\t%s\\t%T@\\t%P\\n' 2>/dev/null"
    );
    let out = tauri::async_runtime::spawn_blocking(move || ssh_output(&conf, &script)).await.map_err(|e| e.to_string())??;
    Ok(out)
}

/// Tous les fichiers d'un dossier du serveur (pour le récupérer en entier) : taille, chemin relatif.
#[tauri::command]
async fn remote_tree(app: AppHandle, path: String) -> Result<String, String> {
    remote_path_ok(&path)?;
    let conf = server_conf(&app)?;
    let script = format!("cd -- {} && find . -type f -printf '%s\\t%P\\n'", sh_quote(&path));
    tauri::async_runtime::spawn_blocking(move || ssh_output(&conf, &script)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn remote_mkdir(app: AppHandle, path: String) -> Result<(), String> {
    remote_path_ok(&path)?;
    let conf = server_conf(&app)?;
    let script = format!("mkdir -p -- {}", sh_quote(&path));
    tauri::async_runtime::spawn_blocking(move || ssh_output(&conf, &script).map(|_| ())).await.map_err(|e| e.to_string())?
}

#[tauri::command]
fn up_start(app: AppHandle, state: tauri::State<'_, Xfers>, path: String) -> Result<u32, String> {
    remote_path_ok(&path)?;
    let conf = server_conf(&app)?;
    let part = format!("{path}.part");
    let remote = format!(
        // jamais d'écrasement : refus si le nom existe déjà, et `mv -n` à la fin
        "if [ -e {q} ]; then echo 'un fichier porte déjà ce nom' >&2; exit 1; fi; \
         mkdir -p -- \"$(dirname -- {q})\" && cat > {p} && mv -n -- {p} {q} && [ ! -e {p} ]",
        q = sh_quote(&path),
        p = sh_quote(&part)
    );
    let mut child = ssh_remote(&conf, &remote)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("ssh introuvable : {e}"))?;
    let stdin = child.stdin.take();
    let id = XFER_ID.fetch_add(1, Ordering::Relaxed);
    state.up.lock().map_err(|e| e.to_string())?.insert(id, (child, stdin, part));
    Ok(id)
}

/// Un morceau de fichier (corps binaire brut), pour l'envoi `x-id`.
#[tauri::command]
async fn up_chunk(request: tauri::ipc::Request<'_>, state: tauri::State<'_, Xfers>) -> Result<(), String> {
    let tauri::ipc::InvokeBody::Raw(data) = request.body() else { return Err("données attendues".into()) };
    let id: u32 = request
        .headers()
        .get("x-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .ok_or("transfert inconnu")?;
    let data = data.clone();
    let stdin = state.up.lock().map_err(|e| e.to_string())?.get_mut(&id).and_then(|u| u.1.take()).ok_or("transfert inconnu")?;
    let (stdin, res) = tauri::async_runtime::spawn_blocking(move || {
        use std::io::Write;
        let mut stdin = stdin;
        let r = stdin.write_all(&data);
        (stdin, r)
    })
    .await
    .map_err(|e| e.to_string())?;
    if let Some(u) = state.up.lock().map_err(|e| e.to_string())?.get_mut(&id) {
        u.1 = Some(stdin);
    }
    res.map_err(|_| "connexion coupée pendant l'envoi".to_string())
}

#[tauri::command]
async fn up_end(state: tauri::State<'_, Xfers>, id: u32) -> Result<(), String> {
    let (child, stdin, _) = state.up.lock().map_err(|e| e.to_string())?.remove(&id).ok_or("transfert inconnu")?;
    drop(stdin); // fin du fichier : `cat` se termine, puis le renommage
    let out = tauri::async_runtime::spawn_blocking(move || child.wait_with_output()).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        let e = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if e.is_empty() { "échec de l'envoi".into() } else { e })
    }
}

#[tauri::command]
async fn up_abort(app: AppHandle, state: tauri::State<'_, Xfers>, id: u32) -> Result<(), String> {
    let Some((mut child, stdin, part)) = state.up.lock().map_err(|e| e.to_string())?.remove(&id) else { return Ok(()) };
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    // on enlève le morceau déjà envoyé
    if let Ok(conf) = server_conf(&app) {
        let script = format!("rm -f -- {}", sh_quote(&part));
        let _ = tauri::async_runtime::spawn_blocking(move || ssh_output(&conf, &script)).await;
    }
    Ok(())
}

/// Nom de fichier Windows sans caractères interdits.
fn safe_name(s: &str) -> String {
    let n: String = s.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c }).collect();
    let n = n.trim().trim_end_matches(['.', ' ']).to_string();
    if n.is_empty() || n == "." || n == ".." { "_".into() } else { n }
}

/// Chemin relatif (a/b/c) rangé sous Téléchargements, sans pouvoir en sortir.
fn safe_join(base: &Path, rel: &str) -> Result<PathBuf, String> {
    let mut p = base.to_path_buf();
    let mut n = 0;
    for part in rel.split('/').filter(|x| !x.is_empty() && *x != ".") {
        if part == ".." {
            return Err("chemin invalide".into());
        }
        p.push(safe_name(part));
        n += 1;
    }
    if n == 0 { Err("chemin invalide".into()) } else { Ok(p) }
}

/// « nom (2).ext » si « nom.ext » existe déjà : on n'écrase jamais rien.
fn unique_path(p: PathBuf) -> PathBuf {
    if !p.exists() {
        return p;
    }
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (2..10_000)
        .map(|i| p.with_file_name(format!("{stem} ({i}){ext}")))
        .find(|c| !c.exists())
        .unwrap_or(p)
}

fn downloads(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().download_dir().map_err(|e| e.to_string())
}

/// Nom libre dans Téléchargements pour un fichier ou un dossier à récupérer.
#[tauri::command]
fn dl_prepare(app: AppHandle, name: String) -> Result<String, String> {
    let p = unique_path(safe_join(&downloads(&app)?, &safe_name(&name))?);
    Ok(p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(name))
}

#[tauri::command]
async fn dl_file(app: AppHandle, state: tauri::State<'_, Xfers>, id: u32, path: String, rel: String) -> Result<String, String> {
    use std::io::{Read, Write};
    remote_path_ok(&path)?;
    let conf = server_conf(&app)?;
    let target = safe_join(&downloads(&app)?, &rel)?;
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let fname = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let part = target.with_file_name(format!("{fname}.part"));
    let mut child = ssh_remote(&conf, &format!("cat -- {}", sh_quote(&path)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("ssh introuvable : {e}"))?;
    let mut stdout = child.stdout.take().ok_or("ssh")?;
    state.down.lock().map_err(|e| e.to_string())?.insert(id, child);
    let (app2, part2) = (app.clone(), part.clone());
    let copied = tauri::async_runtime::spawn_blocking(move || -> Result<u64, String> {
        let mut f = fs::File::create(&part2).map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; 256 * 1024];
        let (mut n, mut last) = (0u64, std::time::Instant::now());
        loop {
            let k = stdout.read(&mut buf).map_err(|e| e.to_string())?;
            if k == 0 {
                break;
            }
            f.write_all(&buf[..k]).map_err(|e| e.to_string())?;
            n += k as u64;
            if last.elapsed() >= std::time::Duration::from_millis(150) {
                let _ = app2.emit("xfer", serde_json::json!({ "id": id, "done": n }));
                last = std::time::Instant::now();
            }
        }
        Ok(n)
    })
    .await
    .map_err(|e| e.to_string())?;
    let child = state.down.lock().map_err(|e| e.to_string())?.remove(&id);
    let ok = match child {
        Some(c) => {
            let out = tauri::async_runtime::spawn_blocking(move || c.wait_with_output()).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
            if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
        }
        None => Err("annulé".to_string()), // retiré par dl_abort
    };
    match (copied, ok) {
        (Ok(n), Ok(())) => {
            let fin = unique_path(target);
            fs::rename(&part, &fin).map_err(|e| e.to_string())?;
            let _ = app.emit("xfer", serde_json::json!({ "id": id, "done": n }));
            Ok(fin.to_string_lossy().into_owned())
        }
        (Err(e), _) | (_, Err(e)) => {
            let _ = fs::remove_file(&part);
            Err(if e.is_empty() { "échec de la récupération".into() } else { e })
        }
    }
}

#[tauri::command]
fn dl_abort(state: tauri::State<'_, Xfers>, id: u32) -> Result<(), String> {
    if let Some(mut c) = state.down.lock().map_err(|e| e.to_string())?.remove(&id) {
        let _ = c.kill();
        let _ = c.wait();
    }
    Ok(())
}

/// Montre un fichier récupéré dans l'explorateur (seulement sous Téléchargements).
#[tauri::command]
fn show_local(app: AppHandle, path: String) -> Result<(), String> {
    let base = downloads(&app)?;
    let p = PathBuf::from(&path);
    if path.is_empty() {
        Command::new("explorer").arg(base).spawn().map_err(|e| e.to_string())?;
    } else if p.starts_with(&base) && !path.contains("..") {
        Command::new("explorer").arg(format!("/select,{}", p.display())).spawn().map_err(|e| e.to_string())?;
    } else {
        return Err("chemin non autorisé".into());
    }
    Ok(())
}

// ---------- Films, livres, séries : recherche en ligne et affiches en cache ----------
// Les recherches passent par ici (pas de souci de CORS) et seulement vers ces sites.
// Les affiches sont téléchargées une fois dans covers/ : elles s'affichent ensuite sans connexion.
const COVER_DIR: &str = "covers";
const WEB_HOSTS: &[&str] = &["en.wikipedia.org", "fr.wikipedia.org", "api.tvmaze.com", "openlibrary.org", "www.googleapis.com", "www.wikidata.org"];
const IMG_HOSTS: &[&str] = &["wikimedia.org", "tvmaze.com", "openlibrary.org", "archive.org", "books.google.com", "googleusercontent.com"];

fn host_ok(url: &str, hosts: &[&str]) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("").split(':').next().unwrap_or("").to_ascii_lowercase();
    hosts.iter().any(|h| host == *h || host.ends_with(&format!(".{h}")))
}

fn http_get(url: &str, max: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let agent = ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(10))
        // Wikipédia refuse (erreur 429) un User-Agent sans adresse de contact
        .user_agent("MonDashboard/1.0 (https://github.com/; application perso)")
        .build();
    let resp = agent.get(url).call().map_err(|e| match e {
        ureq::Error::Status(code, _) => format!("erreur {code}"),
        _ => "hors ligne".to_string(),
    })?;
    let mut buf = Vec::new();
    resp.into_reader().take(max).read_to_end(&mut buf).map_err(|e| e.to_string())?;
    Ok(buf)
}

#[tauri::command]
async fn web_get(url: String) -> Result<String, String> {
    if !host_ok(&url, WEB_HOSTS) {
        return Err("adresse non autorisée".into());
    }
    let bytes = tauri::async_runtime::spawn_blocking(move || http_get(&url, 4 << 20)).await.map_err(|e| e.to_string())??;
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

fn image_path(app: &AppHandle, folder: &str, id: &str) -> Result<PathBuf, String> {
    if id.is_empty() || id.len() > 40 || !id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err("identifiant invalide".into());
    }
    let dir = data_dir(app)?.join(folder);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join(format!("{id}.img")))
}

/// Image en data: URL (et vérifie au passage que c'est bien une image).
fn image_data_url(bytes: &[u8]) -> Option<String> {
    use base64::Engine;
    let mime = if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.starts_with(b"\x89PNG") {
        "image/png"
    } else if bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else if bytes.starts_with(b"GIF8") {
        "image/gif"
    } else if bytes.len() > 12 && &bytes[4..12] == b"ftypavif" {
        "image/avif"
    } else {
        return None;
    };
    Some(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

#[tauri::command]
async fn cache_cover(app: AppHandle, id: String, url: String) -> Result<String, String> {
    if !host_ok(&url, IMG_HOSTS) {
        return Err("adresse d'image non autorisée".into());
    }
    let path = image_path(&app, COVER_DIR, &id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let bytes = http_get(&url, 5 << 20)?;
        let data = image_data_url(&bytes).ok_or("ce n'est pas une image")?;
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
        Ok(data)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn load_cover(app: AppHandle, id: String) -> Option<String> {
    image_data_url(&fs::read(image_path(&app, COVER_DIR, &id).ok()?).ok()?)
}

/// Supprime les affiches des éléments qui n'existent plus.
#[tauri::command]
fn prune_covers(app: AppHandle, keep: Vec<String>) -> Result<u32, String> {
    prune_images(&app, COVER_DIR, &keep)
}

fn prune_images(app: &AppHandle, folder: &str, keep: &[String]) -> Result<u32, String> {
    let Ok(entries) = fs::read_dir(data_dir(app)?.join(folder)) else { return Ok(0) };
    let mut n = 0;
    for p in entries.flatten().map(|e| e.path()) {
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if p.extension().is_some_and(|x| x == "img") && !keep.iter().any(|k| k == stem) && fs::remove_file(&p).is_ok() {
            n += 1;
        }
    }
    Ok(n)
}

// ---------- Envies : liens collés (vêtements, objets…) et leurs photos ----------
// Ici les liens viennent de l'utilisateur : tous les sites publics sont permis, jamais le réseau local.
// Dossier séparé de covers/ pour que le ménage des affiches n'efface pas ces photos.
const WISH_DIR: &str = "wishes";
const WISH_IMG_MAX: usize = 8 << 20;

fn is_public_ip(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_private() || v.is_loopback() || v.is_link_local() || v.is_unspecified() || v.is_broadcast() || v.is_multicast()
                || o[0] == 0 || (o[0] == 100 && (64..128).contains(&o[1])))
        }
        IpAddr::V6(v) => match v.to_ipv4_mapped() {
            Some(v4) => is_public_ip(IpAddr::V4(v4)),
            None => {
                let first = v.segments()[0];
                !(v.is_loopback() || v.is_unspecified() || v.is_multicast() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80)
            }
        },
    }
}

fn web_url(url: &str) -> Result<String, String> {
    let u = tauri::Url::parse(url.trim()).map_err(|_| "lien invalide".to_string())?;
    if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none() || !u.username().is_empty() || u.password().is_some() {
        return Err("lien invalide".into());
    }
    Ok(u.to_string())
}

/// Télécharge une page ou une image publique ; renvoie aussi l'adresse finale (après redirections).
fn http_public(url: &str, accept: &str, max: u64) -> Result<(String, Vec<u8>), String> {
    use std::io::Read;
    use std::net::{SocketAddr, ToSocketAddrs};
    let agent = ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) MonDashboard/1.0")
        // le filtre s'applique aussi aux redirections
        .resolver(|netloc: &str| -> std::io::Result<Vec<SocketAddr>> {
            Ok(netloc.to_socket_addrs()?.filter(|a| is_public_ip(a.ip())).collect())
        })
        .build();
    let resp = agent.get(url).set("Accept", accept).set("Accept-Language", "fr-FR,fr;q=0.9,en;q=0.6").call().map_err(|e| match e {
        ureq::Error::Status(code, _) => format!("erreur {code}"),
        _ => "pas de réponse".to_string(),
    })?;
    let last = resp.get_url().to_string();
    let mut buf = Vec::new();
    resp.into_reader().take(max).read_to_end(&mut buf).map_err(|e| e.to_string())?;
    Ok((last, buf))
}

/// Page d'un article : [adresse finale, HTML]. Le titre, la photo et le prix sont lus côté interface.
#[tauri::command]
async fn wish_page(url: String) -> Result<(String, String), String> {
    let url = web_url(&url)?;
    tauri::async_runtime::spawn_blocking(move || {
        let (last, bytes) = http_public(&url, "text/html,application/xhtml+xml;q=0.9,*/*;q=0.5", 6 << 20)?;
        let head = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]).to_ascii_lowercase();
        let html = if head.contains("charset=iso-8859-1") || head.contains("charset=\"iso-8859-1") {
            bytes.iter().map(|&b| b as char).collect()
        } else {
            String::from_utf8_lossy(&bytes).into_owned()
        };
        Ok((last, html))
    })
    .await
    .map_err(|e| e.to_string())?
}

fn store_wish_image(path: &Path, bytes: &[u8]) -> Result<String, String> {
    if bytes.len() >= WISH_IMG_MAX {
        return Err("image trop lourde".into());
    }
    let data = image_data_url(bytes).ok_or("ce n'est pas une image")?;
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    Ok(data)
}

/// Photo depuis une adresse web.
#[tauri::command]
async fn wish_image_url(app: AppHandle, id: String, url: String) -> Result<String, String> {
    let url = web_url(&url)?;
    let path = image_path(&app, WISH_DIR, &id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let (_, bytes) = http_public(&url, "image/webp,image/jpeg,image/png,image/*;q=0.8", WISH_IMG_MAX as u64)?;
        store_wish_image(&path, &bytes)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Photo collée, déposée ou choisie (en base64).
#[tauri::command]
async fn wish_image_data(app: AppHandle, id: String, data: String) -> Result<String, String> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).map_err(|e| e.to_string())?;
    store_wish_image(&image_path(&app, WISH_DIR, &id)?, &bytes)
}

#[tauri::command]
async fn load_wish_image(app: AppHandle, id: String) -> Option<String> {
    image_data_url(&fs::read(image_path(&app, WISH_DIR, &id).ok()?).ok()?)
}

#[tauri::command]
fn prune_wish_images(app: AppHandle, keep: Vec<String>) -> Result<u32, String> {
    prune_images(&app, WISH_DIR, &keep)
}

/// Ouvre un lien dans le navigateur par défaut.
#[tauri::command]
fn open_link(url: String) -> Result<(), String> {
    let url = web_url(&url)?;
    Command::new("rundll32").arg("url.dll,FileProtocolHandler").arg(url).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

// ---------- Fichiers posés sur l'accueil ----------
// Chaque fichier est une copie rangée dans files/<identifiant>/<nom> : l'original n'est jamais touché,
// et deux fichiers du même nom ne se gênent pas.
const FILES_DIR: &str = "files";
const FILE_PART: &str = ".part"; // nom pendant la copie
/// Ce qui peut exécuter du code quand on l'ouvre : l'interface demande d'abord confirmation.
const RISKY: &[&str] = &[
    "exe", "com", "bat", "cmd", "msi", "msp", "msix", "msixbundle", "appx", "appxbundle", "appinstaller", "application", "appref-ms", "scr", "pif", "cpl",
    "ps1", "psm1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta", "msc", "jar", "py", "pyw", "reg", "inf", "scf", "lnk", "url", "website", "chm",
    "iso", "img", "vhd", "vhdx", "library-ms", "settingcontent-ms",
];

fn file_dir(base: &Path, id: &str) -> Result<PathBuf, String> {
    if id.is_empty() || id.len() > 40 || !id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err("identifiant invalide".into());
    }
    Ok(base.join(FILES_DIR).join(id))
}

fn is_risky(name: &str) -> bool {
    Path::new(name).extension().is_some_and(|e| RISKY.contains(&e.to_string_lossy().to_lowercase().as_str()))
}

fn finish_file(dir: &Path, name: &str) -> Result<String, String> {
    let name = safe_name(name);
    fs::rename(dir.join(FILE_PART), dir.join(&name)).map_err(|e| e.to_string())?;
    Ok(name)
}

fn rename_file(dir: &Path, from: &str, to: &str) -> Result<String, String> {
    let (from, to) = (safe_name(from), safe_name(to));
    let (src, dst) = (dir.join(&from), dir.join(&to));
    if !src.is_file() {
        return Err("fichier introuvable".into());
    }
    // même nom à la casse près : c'est le même fichier, on peut renommer
    if dst.exists() && from.to_lowercase() != to.to_lowercase() {
        return Err("ce nom est déjà pris".into());
    }
    fs::rename(src, dst).map_err(|_| "le fichier est peut-être ouvert ailleurs".to_string())?;
    Ok(to)
}

#[tauri::command]
fn file_start(app: AppHandle, id: String) -> Result<(), String> {
    let base = data_dir(&app)?;
    let dir = file_dir(&base, &id)?;
    fs::create_dir_all(base.join(FILES_DIR)).map_err(|e| e.to_string())?;
    fs::create_dir(&dir).map_err(|e| e.to_string())?; // échoue si l'identifiant existe déjà
    fs::File::create(dir.join(FILE_PART)).map_err(|e| e.to_string())?;
    Ok(())
}

/// Un morceau de fichier (corps binaire brut), ajouté à la copie `x-id`.
#[tauri::command]
async fn file_chunk(app: AppHandle, request: tauri::ipc::Request<'_>) -> Result<(), String> {
    use std::io::Write;
    let tauri::ipc::InvokeBody::Raw(data) = request.body() else { return Err("données attendues".into()) };
    let id = request.headers().get("x-id").and_then(|v| v.to_str().ok()).ok_or("identifiant invalide")?;
    let part = file_dir(&data_dir(&app)?, id)?.join(FILE_PART);
    let mut f = fs::OpenOptions::new().append(true).open(part).map_err(|e| e.to_string())?;
    f.write_all(data).map_err(|e| e.to_string())
}

/// Copie terminée : le fichier prend son vrai nom (renvoyé, il a pu être nettoyé).
#[tauri::command]
fn file_end(app: AppHandle, id: String, name: String) -> Result<String, String> {
    finish_file(&file_dir(&data_dir(&app)?, &id)?, &name)
}

#[tauri::command]
fn file_rename(app: AppHandle, id: String, from: String, to: String) -> Result<String, String> {
    rename_file(&file_dir(&data_dir(&app)?, &id)?, &from, &to)
}

/// Efface la copie, et rien d'autre.
#[tauri::command]
fn file_delete(app: AppHandle, id: String) -> Result<(), String> {
    let dir = file_dir(&data_dir(&app)?, &id)?;
    if dir.exists() { fs::remove_dir_all(dir).map_err(|e| e.to_string()) } else { Ok(()) }
}

/// Ouvre un fichier avec son logiciel habituel. Répond « programme » sans rien lancer si c'en est un et que `sure` est faux.
#[tauri::command]
fn file_open(app: AppHandle, id: String, name: String, sure: bool) -> Result<(), String> {
    let name = safe_name(&name);
    let path = file_dir(&data_dir(&app)?, &id)?.join(&name);
    if !path.is_file() {
        return Err("fichier introuvable".into());
    }
    if is_risky(&name) && !sure {
        return Err("programme".into());
    }
    shell_open(&path)
}

#[cfg(windows)]
fn shell_open(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain(Some(0)).collect::<Vec<u16>>();
    let file = wide(path.as_os_str());
    let dir = wide(path.parent().unwrap_or(path).as_os_str());
    let run = |verb: *const u16| unsafe {
        ShellExecuteW(std::ptr::null_mut(), verb, file.as_ptr(), std::ptr::null(), dir.as_ptr(), SW_SHOWNORMAL) as isize
    };
    let mut code = run(std::ptr::null());
    if code == 31 {
        // aucun logiciel associé : Windows demande lequel utiliser
        code = run(wide(std::ffi::OsStr::new("openas")).as_ptr());
    }
    if code > 32 { Ok(()) } else { Err(format!("Windows n'a pas pu l'ouvrir (code {code})")) }
}

#[cfg(not(windows))]
fn shell_open(_: &Path) -> Result<(), String> {
    Err("Windows seulement".into())
}

// ---------- Bouton du navigateur : articles envoyés par le favori ou l'extension (extension/) ----------
// Écoute seulement sur 127.0.0.1. Un site web ne peut pas s'en servir : il n'a pas le droit d'envoyer
// l'en-tête X-Dashboard (aucune autorisation CORS n'est donnée), et Host / Origin sont vérifiés.
// Le favori passe par notre page /ajout, où il faut cliquer sur « Ajouter » (impossible à mettre dans un cadre).
const EXT_ADDR: &str = "127.0.0.1:47615";
const EXT_MAX: u64 = 48 << 20;

/// Articles reçus, gardés jusqu'à ce que l'interface vienne les chercher.
#[derive(Default)]
struct WishInbox(Mutex<Vec<String>>);

fn ext_request(req: &mut tiny_http::Request) -> Result<String, u16> {
    use std::io::Read;
    let head = |name: &str| {
        req.headers().iter().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name)).map(|h| h.value.as_str().to_string()).unwrap_or_default()
    };
    if head("Host") != EXT_ADDR || head("X-Dashboard") != "1" || (head("Origin").starts_with("http") && head("Origin") != format!("http://{EXT_ADDR}")) {
        return Err(403);
    }
    if req.method() != &tiny_http::Method::Post || req.url() != "/wish" {
        return Err(404);
    }
    let mut body = String::new();
    req.as_reader().take(EXT_MAX).read_to_string(&mut body).map_err(|_| 400u16)?;
    let url = serde_json::from_str::<serde_json::Value>(&body).ok().and_then(|v| v["url"].as_str().map(str::to_string)).ok_or(400u16)?;
    web_url(&url).map_err(|_| 400u16)?;
    Ok(body)
}

/// Pages du favori ; les autres adresses passent par ext_request.
fn ext_page(req: &tiny_http::Request) -> Option<tiny_http::Response<std::io::Cursor<Vec<u8>>>> {
    let host_ok = req.headers().iter().any(|h| h.field.equiv("Host") && h.value.as_str() == EXT_ADDR);
    if req.method() != &tiny_http::Method::Get || !host_ok {
        return None;
    }
    let (body, kind) = match req.url() {
        "/favori" | "/ajout" => (include_str!("../../extension/favori.html"), "text/html; charset=utf-8"),
        "/favori.js" => (include_str!("../../extension/favori.js"), "text/javascript; charset=utf-8"),
        _ => return None,
    };
    let mut res = tiny_http::Response::from_string(body);
    for (k, v) in [
        ("Content-Type", kind),
        ("Content-Security-Policy", "default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; img-src http: https:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"),
        ("Referrer-Policy", "no-referrer"),
        ("X-Content-Type-Options", "nosniff"),
        ("Cache-Control", "no-store"),
    ] {
        res.add_header(tiny_http::Header::from_bytes(k, v).ok()?);
    }
    Some(res)
}

fn serve_ext(on_item: impl Fn(String) + Send + 'static) {
    std::thread::spawn(move || {
        // port déjà pris : le bouton du navigateur ne marche pas, le reste de l'appli si
        let Ok(server) = tiny_http::Server::http(EXT_ADDR) else { return };
        for mut req in server.incoming_requests() {
            if let Some(page) = ext_page(&req) {
                let _ = req.respond(page);
                continue;
            }
            let code = match ext_request(&mut req) {
                Ok(body) => {
                    on_item(body);
                    200
                }
                Err(code) => code,
            };
            let _ = req.respond(tiny_http::Response::empty(code));
        }
    });
}

#[tauri::command]
fn take_wishes(inbox: tauri::State<'_, WishInbox>) -> Vec<String> {
    inbox.0.lock().map(|mut v| std::mem::take(&mut *v)).unwrap_or_default()
}

/// Ouvre dans le navigateur la page qui donne le favori à glisser.
#[tauri::command]
fn open_favori() -> Result<(), String> {
    Command::new("rundll32").arg("url.dll,FileProtocolHandler").arg(format!("http://{EXT_ADDR}/favori")).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

/// Dépose l'extension (contenue dans l'appli) et l'affiche dans l'explorateur :
/// un dossier pour Chrome et ses cousins, un .xpi (un zip) pour Zen.
#[tauri::command]
async fn browser_ext(app: AppHandle, zen: bool) -> Result<(), String> {
    let dir = data_dir(&app)?.join("Extension Dashboard");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let files: [(&str, &[u8]); 4] = [
        ("manifest.json", include_bytes!("../../extension/manifest.json")),
        ("background.js", include_bytes!("../../extension/background.js")),
        ("icon-48.png", include_bytes!("../../extension/icon-48.png")),
        ("icon-128.png", include_bytes!("../../extension/icon-128.png")),
    ];
    for (name, bytes) in files {
        fs::write(dir.join(name), bytes).map_err(|e| e.to_string())?;
    }
    let mut shown = dir.clone();
    if zen {
        use std::os::windows::process::CommandExt;
        let zip = dir.with_extension("zip");
        shown = dir.with_extension("xpi");
        let windir = std::env::var("SystemRoot").map_err(|e| e.to_string())?;
        // le tar de Windows sait faire des zip
        let ok = Command::new(format!("{windir}\\System32\\tar.exe")).args(["-a", "-cf"]).arg(&zip).arg("-C").arg(&dir).args(files.map(|f| f.0))
            .creation_flags(0x0800_0000).status().map_err(|e| e.to_string())?.success();
        if !ok {
            return Err("fichier .xpi non créé".into());
        }
        fs::rename(&zip, &shown).map_err(|e| e.to_string())?;
    }
    Command::new("explorer").arg(format!("/select,{}", shown.display())).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

/// Lance la saisie vocale de Windows (Win+H) dans le champ qui a le focus.
#[tauri::command]
fn voice_typing() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
        let key = |vk: u16, up: bool| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { 0 }, time: 0, dwExtraInfo: 0 },
            },
        };
        let inputs = [key(VK_LWIN, false), key(b'H' as u16, false), key(b'H' as u16, true), key(VK_LWIN, true)];
        SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32);
    }
}

fn main() {
    tauri::Builder::default()
        // Relancer l'appli ramène la fenêtre déjà ouverte au lieu d'en ouvrir une 2e
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_notification::init())
        .invoke_handler(tauri::generate_handler![save_state, backup_now, open_data_dir, voice_typing, server_status, server_config, server_save, server_test, server_authorize, web_get, cache_cover, load_cover, prune_covers,
            remote_ls, remote_tree, remote_mkdir, up_start, up_chunk, up_end, up_abort, dl_prepare, dl_file, dl_abort, show_local,
            wish_page, wish_image_url, wish_image_data, load_wish_image, prune_wish_images, open_link, take_wishes, browser_ext, open_favori,
            file_start, file_chunk, file_end, file_rename, file_delete, file_open])
        .manage(Xfers::default())
        .manage(WishInbox::default())
        .setup(|app| {
            let handle = app.handle().clone();
            let (data, migrated) = initial_state(&handle);
            let js = format!(
                "window.__DASH__ = {}; window.__DASH_MIGRATED__ = {};",
                serde_json::to_string(&data).unwrap_or_else(|_| "null".into()),
                serde_json::to_string(&migrated).unwrap_or_else(|_| "null".into()),
            );

            let win = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("Mon Dashboard")
                .inner_size(1500.0, 950.0)
                .min_inner_size(900.0, 600.0)
                .visible(false)
                .background_color(tauri::window::Color(6, 7, 12, 255))
                .initialization_script(js.as_str())
                // sinon Tauri capture le glisser-déposer (pour les fichiers) et celui des tâches ne marche plus
                .disable_drag_drop_handler()
                // les sons de rappel marchent sans avoir cliqué d'abord
                .additional_browser_args("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required")
                .build()?;

            let app2 = app.handle().clone();
            serve_ext(move |item| {
                if let Ok(mut v) = app2.state::<WishInbox>().0.lock() {
                    v.push(item);
                }
                let _ = app2.emit("wish-in", ());
            });

            // Sur le 2e écran s'il y en a un, agrandie
            let primary = win.primary_monitor().ok().flatten();
            if let Ok(monitors) = win.available_monitors() {
                let second = monitors.into_iter().find(|m| primary.as_ref().map_or(true, |p| p.position() != m.position()));
                if let Some(m) = second {
                    let pos = m.position();
                    let _ = win.set_position(PhysicalPosition::new(pos.x + 40, pos.y + 40));
                }
            }
            let _ = win.maximize();
            let _ = win.show();
            let _ = win.set_focus();
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("erreur au lancement du dashboard");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_valide() {
        for h in ["moi@192.168.1.10", "pi@serveur.local", "mon-alias"] {
            assert!(check_host(h).is_ok(), "{h}");
        }
        for h in ["", "@x", "moi@", "-oProxyCommand=x", "moi@-x", "a b@c", "moi@x;ls", "a@b@c"] {
            assert!(check_host(h).is_err(), "{h}");
        }
    }

    /// Joué par un vrai shell (celui de Git) dans un dossier perso vide ; sauté s'il n'y en a pas.
    #[test]
    fn cle_ajoutee_une_fois() {
        let sh = Path::new(r"C:\Program Files\Git\bin\sh.exe");
        if !sh.exists() {
            return;
        }
        let home = std::env::temp_dir().join(format!("dash-auth-{}", std::process::id()));
        fs::create_dir_all(home.join(".ssh")).unwrap();
        let file = home.join(".ssh/authorized_keys");
        fs::write(&file, "ssh-rsa ANCIENNE sans-retour").unwrap();
        let key = "ssh-ed25519 AAAA l'ordi de moi";
        for _ in 0..2 {
            assert!(Command::new(sh).arg("-c").arg(authorize_script(key)).env("HOME", &home).status().unwrap().success());
        }
        assert_eq!(fs::read_to_string(&file).unwrap(), format!("ssh-rsa ANCIENNE sans-retour\n{key}\n"));
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn fichier_pose_puis_renomme() {
        let base = std::env::temp_dir().join(format!("dash-files-{}", std::process::id()));
        for id in ["", "..", "a/b", r"a\b", "a.b"] {
            assert!(file_dir(&base, id).is_err(), "{id}");
        }
        let dir = file_dir(&base, "abc1").unwrap();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(FILE_PART), "contenu").unwrap();
        assert_eq!(finish_file(&dir, r"..\été, 100% #1.txt").unwrap(), ".._été, 100% #1.txt");
        assert_eq!(rename_file(&dir, ".._été, 100% #1.txt", "Note.txt").unwrap(), "Note.txt");
        assert_eq!(rename_file(&dir, "Note.txt", "note.txt").unwrap(), "note.txt");
        fs::write(dir.join("autre.txt"), "autre").unwrap();
        assert!(rename_file(&dir, "note.txt", "autre.txt").is_err());
        assert_eq!(fs::read_to_string(dir.join("autre.txt")).unwrap(), "autre");
        assert!(rename_file(&dir, "absent.txt", "x.txt").is_err());
        assert!(is_risky("Setup.EXE") && is_risky("a.pdf.lnk") && !is_risky("cv.pdf") && !is_risky("exe"));
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn cle_creee_puis_gardee() {
        let home = std::env::temp_dir().join(format!("dash-test-{}", std::process::id()));
        let a = public_key(&home).unwrap();
        assert!(a.starts_with("ssh-ed25519 "));
        assert_eq!(a, public_key(&home).unwrap());
        fs::remove_dir_all(home).unwrap();
    }
}
