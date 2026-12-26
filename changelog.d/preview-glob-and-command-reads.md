### Fixed

- Opening a Protocol now leaves out steps that read an unwritten export through a leading-wildcard glob (such as `read_csv('*.csv')`) and `command:` steps or hooks that name an unwritten export without declaring `depends_on:`.
