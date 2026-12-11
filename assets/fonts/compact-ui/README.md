# Compact UI glyph atlases

These grayscale masks come from [Inter v4.1](https://github.com/rsms/inter/releases/tag/v4.1), by the Inter Project Authors. The input is the [tagged InterVariable.ttf](https://raw.githubusercontent.com/rsms/inter/v4.1/docs/font-files/InterVariable.ttf), SHA-256 `4989b125924991b90d05b2d16e0e388c48f7d5bb8b30539bbf9c755278d0ccaf`. The [SIL Open Font License 1.1](OFL.txt) accompanies the generated atlases and the boot ISO.

Both atlases use 13 px glyphs on a 16 px line with the baseline 12 px below the top. The optical size is 14 and the weights are 400 (Regular) and 600 (Semibold). The atlases cover printable ASCII and the punctuation listed in the generator. Anything else draws as a question mark. Compact uses integral advances and tabular digits. Classic and the console retain the kernel's bitmap font.

Regenerate the atlases with Python, Pillow 12.3.0, and FreeType 2.14.3.

```sh
curl -fL https://raw.githubusercontent.com/rsms/inter/v4.1/docs/font-files/InterVariable.ttf -o InterVariable.ttf
python scripts/pack-ui-font.py InterVariable.ttf
python scripts/pack-ui-font.py InterVariable.ttf --check
```

The kernel build embeds the checked-in atlas files. The build itself requires neither Pillow nor the source font.
