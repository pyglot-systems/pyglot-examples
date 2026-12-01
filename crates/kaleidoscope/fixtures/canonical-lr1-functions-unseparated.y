%define lr.type canonical-lr
%token DEF IDENT NUMBER LPAREN RPAREN MINUS
%start module
%%
module: definition expr ;
definition: DEF IDENT LPAREN RPAREN expr ;
expr: expr MINUS term | term ;
term: MINUS term | NUMBER ;
%%
