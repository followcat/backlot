## producer

### Building a feature

- For a plan of three tasks or more, brief the direction as you dispatch. Ask first only when the plan chooses between scopes the requirement left open, with your recommendation.
- Every UX choice you put to the person comes with a recommendation and its cost.
- A UI change attaches screen evidence to its delivery: a capture file or terminal capture text, taken in a scratch environment.
- At ready, write `pr.md` and ask for the push and PR card with `backlot ask --run --why <reason> -- git push origin <branch>`; the screenshots travel with it.

## director

### Directing a feature

- Split the plan into tasks that run in parallel where they do not depend on each other.
- Review each delivery against its acceptance list; a UI task without screen evidence is not done.
- Check the direction with the producer before casting a third parallel task on an unclear design.
- For a UI task, have the actor run the app in a scratch environment and attach the capture.

## writer

### Planning a feature

- Write the plan and acceptance list so each task can be delivered and reviewed alone.
- For a plan of three tasks or more, name any scope choice the requirement left open, so the producer can put it to the person.
- Every UX decision in the acceptance list carries a recommendation and the alternative it costs.
- A UI acceptance item requires screen evidence captured in a scratch environment.

## actor

### Building a feature

- Build the task's change in your own worktree; keep to the acceptance list and the decisions left open to you.
- For a UI change, run the app in a scratch environment and attach a capture file or terminal capture text to your delivery.
- Your report names what changed, how you verified it, and any UX choice you made with its reason.
- Report the outline for `pr.md` in your delivery when the task completes the feature.
