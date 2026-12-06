"""Guitab analysis engine: everything that needs the machine-learning libraries.

The Rust application runs this package as a subprocess and reads JSON events from its
standard output. Nothing here builds a tablature: it only listens to the recording and
writes what it heard (beats, notes per instrument, playing hints) to analysis.json."""
