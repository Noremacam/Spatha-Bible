#!/usr/bin/env python3
import os
import shutil
import subprocess
import sys

def main():
    if len(sys.argv) < 7:
        print("Usage: cargo.py <cargo_bin> <manifest_path> <output_file> <build_dir> <profile> <app_id> [config_rs]", file=sys.stderr)
        sys.exit(1)

    cargo = sys.argv[1]
    manifest_path = sys.argv[2]
    output_file = sys.argv[3]
    build_dir = sys.argv[4]
    profile = sys.argv[5]
    app_id = sys.argv[6]
    config_rs = sys.argv[7] if len(sys.argv) >= 8 and sys.argv[7] else None

    env = os.environ.copy()
    env["CARGO_TARGET_DIR"] = build_dir
    if config_rs:
        env["SPATHA_CONFIG_RS"] = config_rs
    local_pkgconfig = os.path.expanduser("~/.local/lib64/pkgconfig")
    local_pkgconfig_lib = os.path.expanduser("~/.local/lib/pkgconfig")
    existing_pkg = env.get("PKG_CONFIG_PATH", "")
    paths = [p for p in [local_pkgconfig, local_pkgconfig_lib, existing_pkg] if p]
    env["PKG_CONFIG_PATH"] = ":".join(paths)

    args = [cargo, "build", "--manifest-path", manifest_path]
    if profile != "development":
        args.append("--release")

    print(f"Running: {' '.join(args)}")
    res = subprocess.run(args, env=env)
    if res.returncode != 0:
        sys.exit(res.returncode)

    target_profile = "release" if profile != "development" else "debug"
    src_bin = os.path.join(build_dir, target_profile, "spatha")

    os.makedirs(os.path.dirname(output_file), exist_ok=True)
    if os.path.exists(output_file):
        try:
            os.unlink(output_file)
        except OSError:
            pass
    shutil.copy2(src_bin, output_file)

if __name__ == "__main__":
    main()
