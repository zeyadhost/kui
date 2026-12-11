# kui icon pack

The desktop and tray use Papirus 20260801. The Workstation Stack mark is from kui.
The selection uses separate symbols for the Linux runner, Event Recorder, and
OpenUI. The smaller tray drawings use a darker foreground for the taskbar.

The Papirus source SVGs are under [GPL-3.0](papirus/LICENSE), with
[upstream credits](papirus/AUTHORS). [catalog.tsv](catalog.tsv) records the
original paths in the [20260801 release](https://github.com/PapirusDevelopmentTeam/papirus-icon-theme/tree/20260801).
The Workstation Stack mark uses kui's [MIT license](../../LICENSE).

Run `make icons` with Python 3, librsvg, and ImageMagick to regenerate the PNG
pack in `build/kui-icon-pack.zip` and the raw RGBA theme module. The ISO build
copies the prebuilt module and the artwork sources, so a normal kernel build
does not need the icon tools. The loader checks the format and size at boot.
