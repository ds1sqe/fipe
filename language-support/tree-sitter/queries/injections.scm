; Injections in nvim-treesitter capture names.

; Comments and docs carry the comment language (TODO, NOTE and links).
([
  (comment)
  (doc)
] @injection.content
  (#set! injection.language "comment"))
