# Contributing

Thanks for taking the time. Issues and pull requests are welcome.

## Before you start

- For a bug, open an issue with the steps to reproduce it.
- For a feature, open an issue first, so we agree on it before you write code. A change that conflicts with an
  accepted decision in [docs/decisions](docs/decisions) needs that decision changed first.

## Making a change

1. Fork, then create a branch from `main`: `git switch -c fix/short-name`.
2. Set up as [docs/development.md](docs/development.md) says, and follow the rules in [CLAUDE.md](CLAUDE.md).
3. Run the checks in its **Definition of done** (§14). They must pass.
4. Commit in [Conventional Commits](https://www.conventionalcommits.org) style: `fix(gradebook): ...`.
5. Open a pull request against `main` and fill in the template.

Keep a pull request to one change. Add a test for a fix, and a line to `CHANGELOG.md` under `Unreleased`
(with **Upgrade notes** when an installation has to do something).
