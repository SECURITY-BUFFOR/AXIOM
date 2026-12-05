# Projects: people, groups and fieldwork

## Members and groups

A project's **Overview** lists who can open and edit it.

* **Members** are added individually, each with their own roles (lead, pentester, reviewer, …).
* **Groups** are added as a whole, with roles for the whole group. Every user in the group is a
  member for as long as they are in the group: adding someone to the group gives them access to
  all its projects, removing them (or removing the group from the project, or deleting the group)
  takes that access away again. Someone who is also a member individually keeps their own
  membership and roles.
* **Access through groups** shows who has access only because of a group.

Groups are managed under **Administration → Groups** by superusers and user managers. Group
names are unique (ignoring case). Guests do not see the group list.

Open editing sessions notice lost access within a minute and become read-only.

API: `GET/POST /api/v1/usergroups/`, `GET/PATCH/DELETE /api/v1/usergroups/<id>/`
(`{name, description, members: [user ids]}`). A project's groups are `groups: [{id, roles}]` in
`PATCH /api/v1/pentestprojects/<id>/`; members carry `direct`, `direct_roles` and `via_groups`.
Saving `members` changes individual memberships only.

## Fieldwork

The **Fieldwork** tab holds the project's working files: scan output, screenshots, captures,
notes from tools. Files are kept in folders, encrypted at rest like all other content.

* Upload with the **Upload** button (files or a whole folder) or drop files and folders from
  your desktop onto the page; folder structure is kept. Same names get a number: `scan (2).xml`
  (names are unique per folder ignoring case).
* Create folders, rename, move (drag items onto a folder or onto the path at the top, or use
  **Move to…**), delete (folders with their contents), select several items at once.
* Click an image to preview it; other files download. **Download** gives a folder, or
  everything, as `.tar.gz`.
* Finished (read-only) projects show fieldwork but do not change it.

Fieldwork is part of full backups and of **Export with notes and files**, which archiving uses,
so archived and restored projects keep it. It is not part of the plain export.

API under `/api/v1/pentestprojects/<id>/fieldwork/`: list (`GET`), `folders/` (`POST {name,
parent}`), `upload/` (multipart `file`, `parent`, optional `name`), `<item>/` (`PATCH {name,
parent}`, `DELETE`), `<item>/download/`, `archive/?folder=<id>`. Files are limited to 100 MB each.

## Writing

* Markdown fields open side by side (write and preview); the choice is remembered. Drag the
  bottom edge of a field to change its height, double-click it to fit the text again.
* Click an image in the preview (or put the cursor on an image and use **Edit image**) to crop,
  rotate, draw boxes, arrows and text, highlight, pixelate or black out parts of it. Saving
  stores a new image and points the text at it; the original stays.
* Finding templates: **Show fields of** picks the design whose finding fields the template
  editor shows; optional fields can be hidden.
