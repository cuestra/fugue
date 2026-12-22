# Fugue timeline package

`timeline::TimelineEvent` and `timeline::Timeline` describe deterministic
timed event documents. `timeline::Player` wraps `time::Sequence`: start
schedules the supplied `time::Step` list relative to the start occurrence,
stop cancels pending events, and a new start cancels the previous invocation.

Use `import timeline;` and then `timeline::Player { start: start; stop: stop;
events: [time::Step { at: 0s; action: => { ... }; }] };`.
