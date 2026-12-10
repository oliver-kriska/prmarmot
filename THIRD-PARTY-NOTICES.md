# Third-party notices

PR Marmot is MIT-licensed (see [LICENSE](LICENSE)). It also includes material from the
projects below, under their own licences.

## Primer Primitives

Source: <https://github.com/primer/primitives>

What PR Marmot takes: colour values.

- The diff reader's built-in colour schemes use Primer's diff colours
  (`local/src/diff_schemes.rs`):
  - **Review** uses the addition and deletion line and word fills, light and dark.
  - **Blue/orange** uses the colour-blind diff fills, light and dark.
- The Classic colour set's light warning and success text colours are based on Primer's
  AA-on-white values (`src/design.rs`).

PR Marmot's syntax colours are its own.

```text
The MIT License (MIT)

Copyright (c) 2018 GitHub Inc.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## open-color

Source: <https://github.com/yeun/open-color>

What PR Marmot takes: colour values for the Classic colour set (`src/design.rs`):

- the gray ramp of Classic light;
- the blues of Classic light and dark (fills, links, focus and selection);
- Classic light's red;
- Classic dark's red, yellow and green status colours.

```text
MIT License

Copyright (c) 2016 heeyeun

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Mantine

Source: <https://github.com/mantinedev/mantine> (the `dark` colour ramp of Mantine 6)

What PR Marmot takes: the gray ramp of the Classic colour set in dark (`src/design.rs`), including its
background, text, raised surfaces, borders and chrome.

```text
MIT License

Copyright (c) 2021 Vitaly Rtishchev

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Syntax grammars (tree-sitter)

The diff reader colours code with tree-sitter grammars compiled into the app through
gpui-component. Each grammar crate below ships in the app. Where a crate carries no licence
file, the copyright line is taken from the upstream repository's licence at the release tag
(or, where noted, it is not yet known).

| Crate | Version | Licence | Copyright | Source |
| --- | --- | --- | --- | --- |
| tree-sitter-astro-next | 0.1.1 | MIT or Apache-2.0 | not stated in the crate or upstream (open) | <https://github.com/PRRPCHT/tree-sitter-astro-next> |
| tree-sitter-bash | 0.23.3 | MIT | Copyright (c) 2017 Max Brunsfeld | <https://github.com/tree-sitter/tree-sitter-bash> |
| tree-sitter-c | 0.24.2 | MIT | Copyright (c) 2014 Max Brunsfeld | <https://github.com/tree-sitter/tree-sitter-c> |
| tree-sitter-cmake | 0.7.6 | MIT | Copyright (c) 2025 Uy Ha | <https://github.com/uyha/tree-sitter-cmake> |
| tree-sitter-css | 0.23.2 | MIT | Copyright (c) 2018 Max Brunsfeld | <https://github.com/tree-sitter/tree-sitter-css> |
| tree-sitter-diff | 0.1.0 | MIT | not stated in the crate or upstream (open) | <https://github.com/tree-sitter/tree-sitter-diff> |
| tree-sitter-elixir | 0.3.5 | Apache-2.0 | Copyright 2021 The Elixir Team; see its NOTICE below | <https://github.com/elixir-lang/tree-sitter-elixir> |
| tree-sitter-embedded-template | 0.23.2 | MIT | Copyright (c) 2018 Max Brunsfeld | <https://github.com/tree-sitter/tree-sitter-embedded-template> |
| tree-sitter-go | 0.23.4 | MIT | Copyright (c) 2014 Max Brunsfeld | <https://github.com/tree-sitter/tree-sitter-go> |
| tree-sitter-graphql | 0.1.0 | MIT | Copyright (c) 2025 Joohwan Oh | <https://github.com/joowani/tree-sitter-graphql> |
| tree-sitter-html | 0.23.2 | MIT | Copyright (c) 2014 Max Brunsfeld | <https://github.com/tree-sitter/tree-sitter-html> |
| tree-sitter-java | 0.23.5 | MIT | Copyright (c) 2017 Ayman Nadeem | <https://github.com/tree-sitter/tree-sitter-java> |
| tree-sitter-javascript | 0.23.1 | MIT | Copyright (c) 2014 Max Brunsfeld | <https://github.com/tree-sitter/tree-sitter-javascript> |
| tree-sitter-jsdoc | 0.23.2 | MIT | Copyright (c) 2018 Max Brunsfeld <maxbrunsfeld@gmail.com> | <https://github.com/tree-sitter/tree-sitter-jsdoc> |
| tree-sitter-json | 0.24.8 | MIT | Copyright (c) 2014 Max Brunsfeld | <https://github.com/tree-sitter/tree-sitter-json> |
| tree-sitter-lua | 0.4.1 | MIT | Copyright (c) 2021 Munif Tanjim | <https://github.com/tree-sitter-grammars/tree-sitter-lua> |
| tree-sitter-make | 1.1.1 | MIT | Copyright (c) 2021 Alexandre A. Muller | <https://github.com/tree-sitter-grammars/tree-sitter-make> |
| tree-sitter-md | 0.5.4 | MIT | Copyright (c) 2021 Matthias Deiml | <https://github.com/tree-sitter-grammars/tree-sitter-markdown> |
| tree-sitter-php | 0.24.2 | MIT | Copyright (c) 2017 Josh Vera, GitHub; Copyright (c) 2019 Max Brunsfeld, Amaan Qureshi, Christian Frøystad, Caleb White | <https://github.com/tree-sitter/tree-sitter-php> |
| tree-sitter-proto | 0.2.0 | MIT | not stated in the crate or upstream (open) | <https://github.com/coder3101/tree-sitter-proto> |
| tree-sitter-python | 0.23.6 | MIT | Copyright (c) 2016 Max Brunsfeld | <https://github.com/tree-sitter/tree-sitter-python> |
| tree-sitter-ruby | 0.23.1 | MIT | Copyright (c) 2016 Rob Rix | <https://github.com/tree-sitter/tree-sitter-ruby> |
| tree-sitter-rust | 0.24.2 | MIT | Copyright (c) 2017 Maxim Sokolov | <https://github.com/tree-sitter/tree-sitter-rust> |
| tree-sitter-sequel | 0.3.13 | MIT | Copyright (c) 2021 Derek Stride | <https://github.com/derekstride/tree-sitter-sql> |
| tree-sitter-svelte-next | 0.1.1 | MIT or Apache-2.0 (used under MIT) | Copyright (c) 2024 Amaan Qureshi <amaanq12@gmail.com> | <https://github.com/PRRPCHT/tree-sitter-svelte-next> |
| tree-sitter-swift | 0.7.4 | MIT | Copyright (c) 2021 alex-pinkus | <https://github.com/alex-pinkus/tree-sitter-swift> |
| tree-sitter-toml-ng | 0.7.0 | MIT | Copyright (c) Ika <ikatyang@gmail.com> (https://github.com/ikatyang) | <https://github.com/tree-sitter-grammars/tree-sitter-toml> |
| tree-sitter-typescript | 0.23.2 | MIT | Copyright (c) 2017 Max Brunsfeld | <https://github.com/tree-sitter/tree-sitter-typescript> |
| tree-sitter-yaml | 0.7.2 | MIT | Copyright (c) 2024 tree-sitter-grammars contributors; Copyright (c) 2019-2021 Ika | <https://github.com/tree-sitter-grammars/tree-sitter-yaml> |
| tree-sitter-zig | 1.1.2 | MIT | Copyright (c) 2024 Amaan Qureshi <amaanq12@gmail.com> | <https://github.com/tree-sitter-grammars/tree-sitter-zig> |

Each MIT grammar above is under this licence, with its own copyright line from the table:

```text
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

tree-sitter-elixir is licensed under the Apache License, Version 2.0
(<https://www.apache.org/licenses/LICENSE-2.0>); the crate carries the licence text. Its upstream
NOTICE at v0.3.5, in full:

```text
LEGAL NOTICE INFORMATION
------------------------

All the files in this distribution are copyright to the terms below.

== All files in src/ except scanner.cc (generated by tree-sitter-cli)

Copyright (c) 2018-2021 Max Brunsfeld

The MIT License (MIT)

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

== Some file fragments in test/corpus/

Copyright (c) 2021 Anantha Kumaran

MIT License

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

== All other files

Copyright 2021 The Elixir Team

Licensed under the Apache License, Version 2.0 (the "License");
you may not use this file except in compliance with the License.
You may obtain a copy of the License at

   https://www.apache.org/licenses/LICENSE-2.0

Unless required by applicable law or agreed to in writing, software
distributed under the License is distributed on an "AS IS" BASIS,
WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
See the License for the specific language governing permissions and
limitations under the License.
```
