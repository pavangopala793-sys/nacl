# Implementation Plan - AI PR Reviewer & Auto PR Creation Integration

This plan outlines how we will automate Pull Request creation whenever a branch is pushed and how we will feed the Implementation Plan to the AI PR Reviewer workflow in GitHub Actions.

## Proposed Changes

### GitHub Workflows

#### [NEW] [auto_pr.yml](file:///home/pavan/Documents/gravitan/.github/workflows/auto_pr.yml)
* Create a new GitHub Action workflow that runs on `push` to any branch (except `main`).
* It will use the GitHub CLI (`gh`) to check if a Pull Request already exists for the pushed branch.
* If no PR exists, it will automatically create a Pull Request with the target base as `main`.

#### [MODIFY] [ai_review.yml](file:///home/pavan/Documents/gravitan/.github/workflows/ai_review.yml)
* Modify the step `Call Gemini API for Review` to check for the presence of `implementation_plan.md` in the repository root.
* If `implementation_plan.md` is present, it will read it and pass it to the Gemini prompt context enclosed in `<implementation_plan>` XML tags.
* Update `PROMPT_INSTRUCTIONS` to direct the AI Reviewer to evaluate the code diff against the proposed implementation plan.

---

## Verification Plan

### Manual Verification
* Commit and push these workflow changes on a feature branch.
* Verify that pushing the branch automatically triggers the `Auto Create Pull Request` workflow on GitHub and successfully creates a Pull Request.
* Verify that the newly created PR triggers the `AI Pull Request Reviewer` workflow and that it parses the `implementation_plan.md` if present.
