[
  "include" "namespace" "attribute" "file_identifier" "file_extension"
  "table" "struct" "enum" "union" "rpc_service" "root_type"
] @keyword

[(comment) (documentation)] @comment
(string_constant) @string
(bool_constant) @boolean
[(int_constant) (float_constant)] @number
(type array_type_fixed_length: (int_lit) @number)

(namespace_decl (full_ident) @label)
(type) @type
(type_decl (identifier) @type)
(enum_decl (identifier) @type)
(union_decl [(identifier) (full_ident)] @type)
(root_decl (identifier) @type)
(rpc_decl (identifier) @type)
(rpc_method rpc_method_name: (identifier) @function)
(rpc_method rpc_parameter: (identifier) @type)
(rpc_method rpc_return_type: (identifier) @type)

(field_decl (identifier) @property)
(attribute_decl ["\"" (identifier)] @attribute)
(field_and_value (identifier) @attribute)
(enum_val_decl (identifier) @constant)
(union_field_decl (identifier) @constant)
(single_value (full_ident) @constant)

"=" @operator
["(" ")" "[" "]" "{" "}" ":" ";" "," "."] @punctuation
