data_conf = configuration_data()
data_conf.set('app_id', application_id)

desktop_in = configure_file(
  input: 'io.github.noremacam.Spatha.desktop.in',
  output: 'io.github.noremacam.Spatha.desktop.in.configured',
  configuration: data_conf,
)

desktop_file = i18n.merge_file(
  input: desktop_in,
  output: '@0@.desktop'.format(application_id),
  type: 'desktop',
  po_dir: '../po',
  install: true,
  install_dir: datadir / 'applications'
)

desktop_utils = find_program('desktop-file-validate', required: false)
if desktop_utils.found()
  test('Validate desktop file', desktop_utils, args: [desktop_file])
endif

appstream_in = configure_file(
  input: 'io.github.noremacam.Spatha.metainfo.xml.in',
  output: 'configured.metainfo.xml.in',
  configuration: data_conf,
)

appstream_file = i18n.merge_file(
  input: appstream_in,
  output: '@0@.metainfo.xml'.format(application_id),
  po_dir: '../po',
  install: true,
  install_dir: datadir / 'metainfo'
)

appstreamcli = find_program('appstreamcli', required: false)
if appstreamcli.found()
  test('Validate metainfo file', appstreamcli, args: ['validate', '--no-net', '--explain', appstream_file])
endif

install_data(
  'io.github.noremacam.Spatha.gschema.xml',
  install_dir: datadir / 'glib-2.0' / 'schemas'
)

compile_schemas = find_program('glib-compile-schemas', required: false)
if compile_schemas.found()
  test('Validate schema file', compile_schemas, args: ['--strict', '--dry-run', meson.current_source_dir()])
endif

install_data(
  'icons/hicolor/scalable/apps/io.github.noremacam.Spatha.svg',
  rename: '@0@.svg'.format(application_id),
  install_dir: datadir / 'icons' / 'hicolor' / 'scalable' / 'apps'
)

install_data(
  'icons/hicolor/symbolic/apps/io.github.noremacam.Spatha-symbolic.svg',
  rename: '@0@-symbolic.svg'.format(application_id),
  install_dir: datadir / 'icons' / 'hicolor' / 'symbolic' / 'apps'
)

gnome.compile_resources(
  'spatha',
  'resources/resources.gresource.xml',
  source_dir: 'resources',
  gresource_bundle: true,
  install: true,
  install_dir: pkgdatadir,
)

install_data(
  'resources/fonts/AtkinsonHyperlegible/AtkinsonHyperlegible-Regular.ttf',
  'resources/fonts/AtkinsonHyperlegible/AtkinsonHyperlegible-Regular.woff2',
  'resources/fonts/AtkinsonHyperlegible/AtkinsonHyperlegible-Bold.woff2',
  'resources/fonts/AtkinsonHyperlegible/AtkinsonHyperlegible-Italic.woff2',
  'resources/fonts/AtkinsonHyperlegible/AtkinsonHyperlegible-BoldItalic.woff2',
  'resources/fonts/AtkinsonHyperlegible/OFL.txt',
  install_dir: pkgdatadir / 'fonts' / 'AtkinsonHyperlegible',
)

install_data(
  'resources/fonts/OpenDyslexic-OFL.txt',
  install_dir: pkgdatadir / 'fonts',
)

install_data(
  'sword/mods.d/kjv.conf',
  install_dir: datadir / 'sword' / 'mods.d',
)

install_data(
  'sword/modules/texts/ztext/kjv/nt.bzs',
  'sword/modules/texts/ztext/kjv/nt.bzv',
  'sword/modules/texts/ztext/kjv/nt.bzz',
  'sword/modules/texts/ztext/kjv/ot.bzs',
  'sword/modules/texts/ztext/kjv/ot.bzv',
  'sword/modules/texts/ztext/kjv/ot.bzz',
  install_dir: datadir / 'sword' / 'modules' / 'texts' / 'ztext' / 'kjv',
)
