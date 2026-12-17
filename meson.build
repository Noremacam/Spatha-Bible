project(
  'spatha',
  'rust',
  version: '0.2.0',
  meson_version: '>= 0.62.0',
  license: 'GPL-2.0-or-later',
)

gnome = import('gnome')
i18n = import('i18n')

base_id = 'io.github.noremacam.Spatha'

if get_option('profile') == 'development'
  application_id = '@0@.Devel'.format(base_id)
else
  application_id = base_id
endif

prefix = get_option('prefix')
bindir = prefix / get_option('bindir')
localedir = prefix / get_option('localedir')
datadir = prefix / get_option('datadir')
pkgdatadir = datadir / meson.project_name()

glib_dep = dependency('glib-2.0', version: '>= 2.76')
gio_dep = dependency('gio-2.0', version: '>= 2.76')
gtk_dep = dependency('gtk4', version: '>= 4.14')
adw_dep = dependency('libadwaita-1', version: '>= 1.6')
webkit_dep = dependency('webkitgtk-6.0', version: '>= 2.44')

subdir('data')
subdir('src')
subdir('po')

install_data(
  'LICENSE',
  install_dir: datadir / 'licenses' / application_id,
)

gnome.post_install(
  glib_compile_schemas: true,
  gtk_update_icon_cache: true,
  update_desktop_database: true,
)
