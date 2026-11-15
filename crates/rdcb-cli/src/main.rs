// SPDX-License-Identifier: AGPL-3.0-only
// SPDX-FileCopyrightText: 2026 SoulInfernoDE
//! `rdcb` — command line interface of Client Builder for RustDesk-based Apps.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use clap::{Arg, ArgAction, ArgMatches, Command};
use rdcb_core::builder::{self, Backend, BuildEvent, BuildRequest};
use rdcb_core::discovery::{self, Ipv4Net, ScanEvent, ScanOptions};
use rdcb_core::i18n::Tr;
use rdcb_core::patch::{self, PatchOutcome, PatchPlan};
use rdcb_core::probe::{self, KeyCheck, ServerReport};
use rdcb_core::signing::{self, BuilderKey};
use rdcb_core::{config_string, ClientProfile, Error};

const APP: &str = "rdcb";

fn profile_args(tr: Tr) -> Vec<Arg> {
    vec![
        Arg::new("profile").long("profile").short('p').value_name("FILE").help(tr.t("cli.arg.profile")),
        Arg::new("host").long("host").value_name("HOST[:PORT]").help(tr.t("cli.arg.host")),
        Arg::new("key").long("key").short('k').value_name("KEY").help(tr.t("cli.arg.key")),
        Arg::new("api").long("api").value_name("URL").help(tr.t("cli.arg.api")),
        Arg::new("relay").long("relay").value_name("HOST[:PORT]").help(tr.t("cli.arg.relay")),
        Arg::new("app-name").long("app-name").value_name("NAME").help(tr.t("cli.arg.app_name")),
    ]
}

fn json_arg(tr: Tr) -> Arg {
    Arg::new("json").long("json").action(ArgAction::SetTrue).help(tr.t("cli.arg.json"))
}

fn cli(tr: Tr) -> Command {
    Command::new(APP)
        .version(env!("CARGO_PKG_VERSION"))
        .about(tr.t("cli.about"))
        .subcommand_required(true)
        .arg_required_else_help(true)
        .disable_help_subcommand(true)
        .subcommand(
            Command::new("discover")
                .about(tr.t("cli.cmd.discover"))
                .arg(Arg::new("net").long("net").value_name("CIDR").action(ArgAction::Append).help(tr.t("cli.arg.net")))
                .arg(Arg::new("port").long("port").value_name("PORT").value_parser(clap::value_parser!(u16)).help(tr.t("cli.arg.port")))
                .arg(json_arg(tr)),
        )
        .subcommand(
            Command::new("probe")
                .about(tr.t("cli.cmd.probe"))
                .arg(Arg::new("host").required(true).value_name("HOST[:PORT]").help(tr.t("cli.arg.host")))
                .arg(Arg::new("key").long("key").short('k').value_name("KEY").help(tr.t("cli.arg.probe_key")))
                .arg(json_arg(tr)),
        )
        .subcommand(
            Command::new("config-string")
                .about(tr.t("cli.cmd.config_string"))
                .args(profile_args(tr))
                .arg(Arg::new("exe-name").long("exe-name").action(ArgAction::SetTrue).help(tr.t("cli.arg.exe_name"))),
        )
        .subcommand(
            Command::new("keygen")
                .about(tr.t("cli.cmd.keygen"))
                .arg(Arg::new("out").long("out").short('o').required(true).value_name("FILE").help(tr.t("cli.arg.key_out"))),
        )
        .subcommand(
            Command::new("sign")
                .about(tr.t("cli.cmd.sign"))
                .args(profile_args(tr))
                .arg(Arg::new("key-file").long("key-file").required(true).value_name("FILE").help(tr.t("cli.arg.key_file")))
                .arg(Arg::new("out").long("out").short('o').value_name("FILE").help(tr.t("cli.arg.out"))),
        )
        .subcommand(
            Command::new("build")
                .about(tr.t("cli.cmd.build"))
                .args(profile_args(tr))
                .arg(Arg::new("key-file").long("key-file").value_name("FILE").help(tr.t("cli.arg.key_file_optional")))
                .arg(Arg::new("target").long("target").short('t').value_name("TARGET")
                    .value_parser(builder::TARGETS.iter().map(|(t, _)| *t).collect::<Vec<_>>())
                    .default_value("linux").help(tr.t("cli.arg.target")))
                .arg(Arg::new("recipe").long("recipe").value_name("FILE").help(tr.t("cli.arg.recipe")))
                .arg(Arg::new("ssh").long("ssh").value_name("DEST").help(tr.t("cli.arg.ssh")))
                .arg(Arg::new("ssh-port").long("ssh-port").value_name("PORT").value_parser(clap::value_parser!(u16)).help(tr.t("cli.arg.ssh_port")))
                .arg(Arg::new("identity").long("identity").short('i').value_name("FILE").help(tr.t("cli.arg.identity")))
                .arg(Arg::new("remote-dir").long("remote-dir").value_name("DIR").help(tr.t("cli.arg.remote_dir")))
                .arg(Arg::new("tag").long("tag").value_name("TAG").help(tr.t("cli.arg.tag")))
                .arg(Arg::new("rdcb-bin").long("rdcb-bin").value_name("PATH").help(tr.t("cli.arg.rdcb_bin")))
                .arg(Arg::new("upload-rdcb").long("upload-rdcb").value_name("FILE").help(tr.t("cli.arg.upload_rdcb")))
                .arg(Arg::new("out-dir").long("out-dir").short('o').value_name("DIR").default_value("dist").help(tr.t("cli.arg.out_dir"))),
        )
        .subcommand(
            Command::new("patch")
                .about(tr.t("cli.cmd.patch"))
                .args(profile_args(tr))
                .arg(Arg::new("source").long("source").short('s').required(true).value_name("DIR").help(tr.t("cli.arg.source")))
                .arg(Arg::new("key-file").long("key-file").value_name("FILE").help(tr.t("cli.arg.key_file_optional")))
                .arg(json_arg(tr)),
        )
}

fn main() -> ExitCode {
    let tr = Tr::from_env();
    let m = cli(tr).get_matches();
    let result = match m.subcommand() {
        Some(("discover", a)) => cmd_discover(tr, a),
        Some(("probe", a)) => cmd_probe(tr, a),
        Some(("config-string", a)) => cmd_config_string(a),
        Some(("keygen", a)) => cmd_keygen(tr, a),
        Some(("sign", a)) => cmd_sign(a),
        Some(("patch", a)) => cmd_patch(tr, a),
        Some(("build", a)) => cmd_build(tr, a),
        _ => unreachable!("subcommand_required"),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!(
                "{}",
                tr.f(
                    "error.line",
                    &[("message", &tr.t(&format!("error.{}", e.code()))), ("detail", &e.to_string())]
                )
            );
            ExitCode::FAILURE
        }
    }
}

type Res = Result<(), Error>;

fn load_profile(a: &ArgMatches) -> Result<ClientProfile, Error> {
    let mut p = match a.get_one::<String>("profile") {
        Some(f) => serde_json::from_str(&std::fs::read_to_string(f)?)?,
        None => ClientProfile::default(),
    };
    let set = |dst: &mut String, name: &str| {
        if let Some(v) = a.get_one::<String>(name) {
            *dst = v.clone();
        }
    };
    set(&mut p.host, "host");
    set(&mut p.key, "key");
    set(&mut p.api, "api");
    set(&mut p.relay, "relay");
    set(&mut p.app_name, "app-name");
    p.validate()?;
    Ok(p)
}

fn load_key(path: &str) -> Result<BuilderKey, Error> {
    BuilderKey::from_base64(&std::fs::read_to_string(path)?)
}

fn print_json(v: &impl serde::Serialize) -> Res {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

fn cmd_discover(tr: Tr, a: &ArgMatches) -> Res {
    let mut opts = ScanOptions::default();
    if let Some(nets) = a.get_many::<String>("net") {
        opts.networks = nets.map(|n| Ipv4Net::parse(n)).collect::<Result<_, _>>()?;
    }
    if let Some(p) = a.get_one::<u16>("port") {
        opts.port = *p;
    }
    let json = a.get_flag("json");
    if !json {
        let nets = if opts.networks.is_empty() { discovery::local_networks()? } else { opts.networks.clone() };
        let list: Vec<String> = nets.iter().map(|n| n.to_string()).collect();
        eprintln!("{}", tr.f("msg.scanning", &[("networks", &list.join(", "))]));
    }
    let found = discovery::scan(&opts, move |ev| {
        if json {
            return;
        }
        match ev {
            ScanEvent::Progress { done, total } => {
                eprint!("\r{}", tr.f("msg.progress", &[("done", &done.to_string()), ("total", &total.to_string())]));
            }
            ScanEvent::Found { report } => {
                eprintln!("\r{}", tr.f("msg.found", &[("host", &report.host)]));
            }
            ScanEvent::Started { .. } => {}
        }
    })?;
    if json {
        return print_json(&found);
    }
    eprintln!();
    if found.is_empty() {
        println!("{}", tr.t("msg.no_servers"));
    }
    for r in &found {
        print_report(tr, r);
        println!();
    }
    Ok(())
}

fn cmd_probe(tr: Tr, a: &ArgMatches) -> Res {
    let host = a.get_one::<String>("host").expect("required");
    let key = a.get_one::<String>("key").map(String::as_str);
    let report = probe::full_report(
        host,
        probe::KeyProbe { check_required: true, key },
        Duration::from_secs(3),
    );
    if a.get_flag("json") {
        return print_json(&report);
    }
    print_report(tr, &report);
    if key.is_some() {
        eprintln!("{}", tr.t("msg.key_check_logged"));
    }
    Ok(())
}

fn print_report(tr: Tr, r: &ServerReport) {
    let state = |b: bool| tr.t(if b { "state.open" } else { "state.closed" });
    println!("{}", tr.f("probe.server", &[("host", &r.host)]));
    match (&r.rendezvous, &r.rendezvous_error) {
        (Some(i), _) => {
            println!("  {}", tr.f("probe.rendezvous_ok", &[("addr", &i.addr), ("rtt", &i.rtt_ms.to_string())]));
            if !i.rendezvous_servers.is_empty() {
                println!("  {}", tr.f("probe.announced", &[("servers", &i.rendezvous_servers.join(", "))]));
            }
        }
        (None, e) => println!("  {}", tr.f("probe.rendezvous_fail", &[("error", e.as_deref().unwrap_or("-"))])),
    }
    println!("  {}", tr.f("probe.relay", &[("state", &state(r.relay_open))]));
    println!("  {}", tr.f("probe.websocket", &[("state", &state(r.websocket_open))]));
    match &r.api {
        Some(api) => println!("  {}", tr.f("probe.api", &[("url", &api.url), ("status", &api.status.to_string())])),
        None => println!("  {}", tr.t("probe.api_none")),
    }
    match r.key_required {
        Some(true) => println!("  {}", tr.t("probe.key_required")),
        Some(false) => println!("  {}", tr.t("probe.key_not_required")),
        None => {}
    }
    match r.key_check {
        Some(KeyCheck::Accepted) => println!("  {}", tr.t("probe.key_accepted")),
        Some(KeyCheck::Rejected) => println!("  {}", tr.t("probe.key_rejected")),
        None => {}
    }
}

fn cmd_config_string(a: &ArgMatches) -> Res {
    let p = load_profile(a)?;
    if a.get_flag("exe-name") {
        println!("{}", config_string::windows_exe_name(&p.app_name, &p)?);
    } else {
        println!("{}", config_string::encode(&p)?);
    }
    Ok(())
}

fn write_private(path: &Path, content: &str) -> Res {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(content.as_bytes())?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        if path.exists() {
            return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists).into());
        }
        std::fs::write(path, content)?;
        Ok(())
    }
}

fn cmd_keygen(tr: Tr, a: &ArgMatches) -> Res {
    let out = PathBuf::from(a.get_one::<String>("out").expect("required"));
    let k = BuilderKey::generate();
    write_private(&out, &format!("{}\n", k.secret_base64()))?;
    eprintln!("{}", tr.f("msg.keygen_saved", &[("path", &out.display().to_string())]));
    println!("{}", k.public_base64());
    Ok(())
}

fn cmd_sign(a: &ArgMatches) -> Res {
    let p = load_profile(a)?;
    let k = load_key(a.get_one::<String>("key-file").expect("required"))?;
    let txt = signing::sign_custom_txt(&p, &k)?;
    match a.get_one::<String>("out") {
        Some(f) => std::fs::write(f, txt)?,
        None => println!("{txt}"),
    }
    Ok(())
}

fn cmd_build(tr: Tr, a: &ArgMatches) -> Res {
    let s = |n: &str| a.get_one::<String>(n).cloned();
    let backend = match s("ssh") {
        Some(destination) => Backend::Ssh {
            destination,
            port: a.get_one::<u16>("ssh-port").copied(),
            identity_file: s("identity").map(PathBuf::from),
            remote_dir: s("remote-dir").unwrap_or_else(|| "/opt/rdcb".into()),
        },
        None => Backend::Local,
    };
    let req = BuildRequest {
        backend,
        recipe: PathBuf::from(s("recipe").unwrap_or_else(|| {
            builder::recipe_for_target(&s("target").expect("has default"))
                .expect("validated by clap")
                .to_owned()
        })),
        profile: load_profile(a)?,
        signing_key: s("key-file").map(std::fs::read_to_string).transpose()?.map(|k| k.trim().to_owned()),
        rustdesk_tag: s("tag"),
        rdcb_bin: s("rdcb-bin"),
        local_rdcb: s("upload-rdcb").map(PathBuf::from).or_else(|| std::env::current_exe().ok()),
        output_dir: PathBuf::from(s("out-dir").expect("has default")),
    };
    if let Some(k) = &req.signing_key {
        BuilderKey::from_base64(k)?;
    }
    builder::run(&req, &|ev| match ev {
        BuildEvent::Step { name } => eprintln!("{}", tr.f("msg.build_step", &[("name", &name)])),
        BuildEvent::Log { line } => eprintln!("{line}"),
        BuildEvent::Artifact { .. } => {}
        BuildEvent::Reconnecting { attempt } => {
            eprintln!("{}", tr.f("msg.build_reconnect", &[("attempt", &attempt.to_string())]))
        }
        BuildEvent::Finished { artifacts, .. } => {
            for p in artifacts {
                println!("{}", tr.f("msg.build_artifact", &[("path", &p.display().to_string())]));
            }
        }
    })?;
    Ok(())
}

fn cmd_patch(tr: Tr, a: &ArgMatches) -> Res {
    let p = load_profile(a)?;
    let key = a.get_one::<String>("key-file").map(|f| load_key(f)).transpose()?;
    let root = PathBuf::from(a.get_one::<String>("source").expect("required"));
    let results = patch::patch_source(&root, &PatchPlan { profile: &p, builder_key: key.as_ref() })?;
    if a.get_flag("json") {
        return print_json(&results);
    }
    for r in results {
        let k = match r.outcome {
            PatchOutcome::Applied => "msg.patch_applied",
            PatchOutcome::AlreadyApplied => "msg.patch_already",
            PatchOutcome::Skipped => "msg.patch_skipped",
        };
        println!("{}", tr.f(k, &[("file", &r.file)]));
    }
    Ok(())
}
