The Lua files here come from [Paul Hrimiuc's openui-lua](https://github.com/hpaul/openui-lua/tree/247683c079b9880964c43cbbccfa26cd2dbfa588/core/openui) at `247683c`, under the [MIT license](LICENSE).

- `js.lua` and `builtins.lua` are unchanged. `binop.lua` extracts the binary operators from `evaluate.lua`.
- `lexer.lua` and `parser.lua` adapt the tokenizer, statement splitter and Pratt parser for complete, bounded files. They keep byte positions and reject malformed input and incomplete tails. Streaming repair and Markdown preprocessing are omitted.
- The [Kobo adapter](https://github.com/hpaul/openui-lua/blob/247683c079b9880964c43cbbccfa26cd2dbfa588/adapters/eink/clay.lua) uses native Clay. kui uses a Lua grid and a small evaluator that also accounts for repeated references. Neither backend imports KOReader, Clay or the pen and network stack.
