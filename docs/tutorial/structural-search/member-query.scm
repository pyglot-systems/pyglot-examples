# Capture each JSON object key and its value.
(component:Member
  (terminal:STRING) @key # the key is the immediate STRING child
  (component:Value) @value)
