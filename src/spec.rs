//! The fixed container spec. A pure function of validated inputs — the runner never
//! forwards caller-supplied Docker JSON.

use crate::config::Limits;
use crate::validate::Job;
use serde_json::{json, Value};

/// Build the Docker `POST /containers/create` body for a validated job.
///
/// Invariants (unit-tested): no `Binds`, no `PortBindings`, no `CapAdd`, no `Devices`,
/// no `ExtraHosts`; `NetworkMode` is `none`; `CapDrop` is `ALL`; `SecurityOpt` carries
/// `no-new-privileges`; memory/cpu/pids come from the operator limits; logging is off.
pub fn build_container_spec(job: &Job, limits: &Limits) -> Value {
    let mut env = vec!["HOME=/work".to_string()];
    for (k, v) in &job.env {
        env.push(format!("{k}={v}"));
    }
    let nano_cpus = (limits.cpus * 1_000_000_000.0) as i64;
    let memory = limits.memory_mb * 1024 * 1024;

    json!({
        "Image": job.image,
        "Entrypoint": [job.cmd[0]],
        "Cmd": job.cmd[1..],
        "Env": env,
        "WorkingDir": "/work",
        "User": "10001:10001",
        "Tty": false,
        "AttachStdout": false,
        "AttachStderr": false,
        "AttachStdin": false,
        "OpenStdin": false,
        "HostConfig": {
            "NetworkMode": "none",
            "CapDrop": ["ALL"],
            "SecurityOpt": ["no-new-privileges"],
            "Memory": memory,
            "NanoCpus": nano_cpus,
            "PidsLimit": limits.pids,
            "Privileged": false,
            "ReadonlyRootfs": false,
            "AutoRemove": false,
            // No LogConfig: the daemon default (json-file, host rotation) is required —
            // GET /containers/{id}/logs cannot read a container with the `none` driver.
            "Tmpfs": {"/tmp": "rw,noexec,nosuid,size=64m"}
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validate::Job;
    use std::collections::BTreeMap;

    fn limits() -> Limits {
        Limits {
            images: vec!["alpine:3.20".into()],
            default_timeout_seconds: 60,
            max_timeout_seconds: 300,
            max_output_bytes: 262_144,
            max_files: 20,
            max_files_bytes: 2_097_152,
            max_env: 50,
            memory_mb: 512,
            cpus: 1.0,
            pids: 128,
        }
    }

    fn job() -> Job {
        let mut env = BTreeMap::new();
        env.insert("FOO".to_string(), "bar".to_string());
        Job {
            image: "alpine:3.20".into(),
            cmd: vec!["sh".into(), "-c".into(), "echo hi".into()],
            env,
            files: BTreeMap::new(),
            stdin: None,
            timeout_seconds: 60,
            owner: None,
        }
    }

    #[test]
    fn spec_has_fixed_hardening_and_no_escapes() {
        let spec = build_container_spec(&job(), &limits());
        let hc = &spec["HostConfig"];

        assert_eq!(spec["Image"], "alpine:3.20");
        assert_eq!(spec["Entrypoint"], json!(["sh"]));
        assert_eq!(spec["Cmd"], json!(["-c", "echo hi"]));
        assert_eq!(spec["WorkingDir"], "/work");
        assert_eq!(spec["User"], "10001:10001");
        assert_eq!(spec["Tty"], false);
        assert_eq!(spec["AttachStdout"], false);
        assert_eq!(spec["AttachStderr"], false);
        assert_eq!(spec["AttachStdin"], false);
        assert_eq!(spec["OpenStdin"], false);
        assert_eq!(spec["Env"], json!(["HOME=/work", "FOO=bar"]));

        assert_eq!(hc["NetworkMode"], "none");
        assert_eq!(hc["CapDrop"], json!(["ALL"]));
        assert_eq!(hc["SecurityOpt"], json!(["no-new-privileges"]));
        assert_eq!(hc["Memory"], 512 * 1024 * 1024);
        assert_eq!(hc["NanoCpus"], 1_000_000_000i64);
        assert_eq!(hc["PidsLimit"], 128);
        assert_eq!(hc["Privileged"], false);
        assert_eq!(hc["ReadonlyRootfs"], false);
        assert_eq!(hc["AutoRemove"], false);
        // Default daemon logging (json-file with host rotation) — LogConfig `none` would
        // make GET /containers/{id}/logs fail ("logging driver does not support reading").
        assert!(hc.get("LogConfig").is_none());
        assert_eq!(hc["Tmpfs"]["/tmp"], "rw,noexec,nosuid,size=64m");

        for forbidden in ["Binds", "PortBindings", "CapAdd", "Devices", "ExtraHosts"] {
            assert!(
                hc.get(forbidden).is_none(),
                "HostConfig must not carry {forbidden}"
            );
        }
        assert!(spec.get("Binds").is_none());
        assert!(spec.get("PortBindings").is_none());
        assert!(spec.get("CapAdd").is_none());
        assert!(spec.get("Devices").is_none());
        assert!(spec.get("ExtraHosts").is_none());
    }

    #[test]
    fn spec_scales_with_limits() {
        let mut l = limits();
        l.memory_mb = 2048;
        l.cpus = 4.0;
        l.pids = 512;
        let spec = build_container_spec(&job(), &l);
        assert_eq!(spec["HostConfig"]["Memory"], 2048i64 * 1024 * 1024);
        assert_eq!(spec["HostConfig"]["NanoCpus"], 4_000_000_000i64);
        assert_eq!(spec["HostConfig"]["PidsLimit"], 512);
    }
}
