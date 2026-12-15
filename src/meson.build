global_conf = configuration_data()
global_conf.set_quoted('APP_ID', application_id)
global_conf.set_quoted('BASE_ID', base_id)
global_conf.set_quoted('PKGDATADIR', pkgdatadir)
global_conf.set_quoted('PROFILE', get_option('profile'))
global_conf.set_quoted('VERSION', meson.project_version())
global_conf.set_quoted('GETTEXT_PACKAGE', meson.project_name())
global_conf.set_quoted('LOCALEDIR', localedir)

config_rs = configure_file(
  input: 'config.rs.in',
  output: 'config.rs',
  configuration: global_conf
)

# Run cargo via build-aux/cargo.py
cargo = find_program('cargo', required: false)
cargo_script = meson.project_source_root() / 'build-aux' / 'cargo.py'

cargo_options = [
  cargo_script,
  cargo.found() ? cargo.full_path() : 'cargo',
  meson.project_source_root() / 'Cargo.toml',
  meson.current_build_dir() / meson.project_name(),
  meson.current_build_dir() / 'target',
  get_option('profile'),
  application_id,
  meson.current_build_dir() / 'config.rs',
]

custom_target(
  'cargo-build',
  build_by_default: true,
  build_always_stale: true,
  output: meson.project_name(),
  console: true,
  install: true,
  install_dir: bindir,
  command: cargo_options,
  input: [config_rs],
)
