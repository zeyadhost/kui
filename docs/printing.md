# Print a session receipt

Use a trusted network. The printer must accept unencrypted IPP and 600 dpi grayscale PWG Raster. The command prints the sample receipt, so check the queue and paper before sending it.

## Print from kui

Press **F3** and run `print 192.0.2.40 a4`, replacing the example address with the printer’s IPv4 address. **Enter sends one real job if the checks pass.** Choose `letter`, `a4` or `a5` to match the tray. The command prints the [practice log](../openui-core/examples/openui-paper/receipt.oui) with a fresh eight-character base32 code. It does not register the code, read files or use an API key.

Terminal shows the destination, `Checking printer...`, then the code and `Sending … PWG bytes...`. Look for `IPP accepted job 31: processing` with the printer’s own job ID and state. Check the queue for **OpenUI receipt** and match the code on the sheet to the one on screen. Acceptance alone does not confirm paper output.

The default destination is `/ipp/print` on port 631. Use `IPv4:port` for a different port. If the response times out, check the print queue before sending another copy.

## Save a page on the host

From a [source checkout](build.md), use the example below to write a raster file locally. This step sends nothing to the printer.

```sh
cargo build --locked -p openui-core --example openui-paper
paper=target/debug/examples/openui-paper
sample=openui-core/examples/openui-paper/receipt.oui
"$paper" "$sample" --media letter --code KUI7V2PM --file receipt.pwg
cargo test --locked -p openui-core --example openui-paper
```

`--file` never contacts a printer. Match `--media` to the loaded paper (`letter` by default, `a4` or `a5`). The receipt is compact, but the raster always covers the entire selected sheet. The tool uses kui's 8×16 bitmap glyphs with integer scaling and only black and white samples in `sgray_8`. It prints ASCII text, headers, stats and dividers, stacking rows and containers vertically. It rejects unsupported components and page overflow.

## Print from the host

Replace `HP_LaserJet_M15w` with the name of your CUPS queue. Check the reported formats, paper sizes and resolution before continuing.

```sh
uri=$(LC_ALL=C lpstat -v HP_LaserJet_M15w | awk '{print $NF}')
ipptool -T 5 -tv "$uri" get-printer-attributes.test
```

Choose **one** command per sheet. The first uses the example program. The second submits the raster file with `ipptool`.

```sh
"$paper" "$sample" --media letter --code KUI7V2PM --printer "$uri"
ipptool -tv -d filetype=image/pwg-raster -f receipt.pwg "$uri" print-job.test
```
