# Tag queries

These `.scm` files say what counts as a definition (`@name.definition.*`) or a reference (`@name.reference.*`) in each
language. They come from Aider (https://github.com/Aider-AI/aider, `aider/queries/`, Apache License 2.0), which
adapted them from the tags.scm of each tree-sitter grammar (MIT License):

| File | Aider source | Grammar |
|---|---|---|
| rust.scm | tree-sitter-language-pack/rust-tags.scm | tree-sitter/tree-sitter-rust (MIT) |
| python.scm | tree-sitter-language-pack/python-tags.scm | tree-sitter/tree-sitter-python (MIT) |
| javascript.scm | tree-sitter-language-pack/javascript-tags.scm | tree-sitter/tree-sitter-javascript (MIT) |
| typescript.scm | tree-sitter-languages/typescript-tags.scm | tree-sitter/tree-sitter-typescript (MIT) |
| csharp.scm | tree-sitter-language-pack/csharp-tags.scm | tree-sitter/tree-sitter-c-sharp (MIT) |
| go.scm | tree-sitter-language-pack/go-tags.scm | tree-sitter/tree-sitter-go (MIT) |
| java.scm | tree-sitter-language-pack/java-tags.scm | tree-sitter/tree-sitter-java (MIT) |

Copyright for the Aider adaptations: Paul Gauthier and Aider contributors, licensed under the Apache License,
Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Unchanged, except where a pattern names a node the
grammar version Relie builds with doesn't have: such patterns are skipped at load time, not edited.

TypeScript runs `typescript.scm` followed by `javascript.scm` (TypeScript's grammar extends JavaScript's, and the
TypeScript file alone has no call references).
