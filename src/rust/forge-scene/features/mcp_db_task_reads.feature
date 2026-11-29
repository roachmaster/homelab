Feature: Agents retrieve compact task details on demand

Scenario: A connected reader starts with a brief
  Given a connected agent can read tasks from the selected task source
  When the agent requests a task without a section
  Then the response contains the brief and excludes the assignment

Scenario: A connected reader pulls the assignment
  Given a connected agent can read tasks from the selected task source
  When the agent requests the assignment section
  Then the response contains the task instructions without unrelated fields

Scenario: Malformed input does not reach the task source
  Given a connected agent can read tasks from the selected task source
  When the agent requests an invalid task identifier
  Then the response reports refusal and no task read occurs

Scenario: A principal without read scope cannot pull tasks
  Given a connected agent may request a task without read scope
  When the agent requests a task without a section
  Then the response reports refusal and no task read occurs

Scenario: Missing tasks do not produce invented assignments
  Given a connected agent can read tasks from an empty task source
  When the agent requests the assignment section
  Then the response reports a missing task after one read
