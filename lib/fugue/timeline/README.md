# Fugue timeline package

`timeline::TimelineEvent` and `timeline::Timeline` describe deterministic
timed event documents. `timeline::Player` schedules events on a start
occurrence, cancels on stop and retriggers with last-start-wins behavior.

Use `import timeline;` and then `timeline::Player { start: start; stop: stop;
events: [...] };`. Seek and looping evaluators remain follow-up work.
