%define lr.type canonical-lr
%token IF THEN ELSE NUMBER PLUS
%start expr
%%
expr: expr PLUS term | term ;
term: IF expr THEN expr ELSE expr | NUMBER ;
%%
