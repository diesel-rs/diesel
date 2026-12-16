CREATE TABLE `json with some "' escaping`(
    id int PRIMARY KEY, 
    `this ```` needs escaping too` JSON NOT NULL, 
    `noescapingneeded` JSON NOT NULL, 
    ```"'?!_-{}[]~+*#;'"``` JSON NOT NULL
);