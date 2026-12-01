(record (record_fields)? @class.inside) @class.around
(map (map_entries)? @class.inside) @class.around
(sequence "[" . (_)? @class.inside (_)? @class.inside . "]") @class.around
(nominal_record
  arguments: (arguments "(" . (_)? @class.inside (_)? @class.inside . ")")) @class.around
(choice_literal
  arguments: (arguments "(" . (_)? @class.inside (_)? @class.inside . ")")) @class.around

(comment) @comment.around
