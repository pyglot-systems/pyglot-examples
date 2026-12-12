" Proposed filetype registration for Pyglot structural-query files.
"
" `.pgq` is the file dialect of the query language: `#` line comments run to
" end-of-line and are stripped before the strict compiler sees the text. The
" inline query syntax (--query) keeps exact bytes and does not treat `#` as a
" comment; this registration claims only the file extension.
"
" `.scm` is deliberately NOT claimed here: it stays an explicit CLI input
" (--query-file accepts any path) and is never auto-associated with a query
" filetype. No Vim syntax file is provided for this language by design;
" editor-side highlighting belongs to the LSP integration once query-language
" descriptions exist.
autocmd BufRead,BufNewFile *.pgq setfiletype pyglot-query