# TODO:
# - Check for a bat upgrade as it might bring new language support/themes

release: \
	clean \
	check-environment \
	bump-version \
	create-draft-release \
	push-release-tag \
	bump-version-in-documentation-links


clean:
	rm -fr .make-sentinels


check-environment:
	[ -n  "$$DELTA_OLD_VERSION" ]
	[ -n  "$$DELTA_NEW_VERSION" ]
	mkdir -p .make-sentinels
	cargo test
	@echo "Release: $$DELTA_OLD_VERSION => $$DELTA_NEW_VERSION"


BUMP_VERSION_SENTINEL=.make-sentinels/bump-version
bump-version: $(BUMP_VERSION_SENTINEL)
$(BUMP_VERSION_SENTINEL): | check-environment
	@echo Bumping version in Cargo.toml
	perl -pi -e "s,^version = \"$$DELTA_OLD_VERSION\",version = \"$$DELTA_NEW_VERSION\",g" Cargo.toml
	cargo build --release
	$(MAKE) shell-completion
	git add Cargo.toml Cargo.lock etc/completion
	git commit -m "Bump version" || true
	touch $(BUMP_VERSION_SENTINEL)


create-draft-release:
	[ -n  "$$DELTA_OLD_VERSION" ]
	[ -n  "$$DELTA_NEW_VERSION" ]
	gh release create "$$DELTA_NEW_VERSION" --draft --generate-notes --notes-start-tag "$$DELTA_OLD_VERSION"


PUSH_RELEASE_TAG_SENTINEL=.make-sentinels/push-release-tag
push-release-tag: $(PUSH_RELEASE_TAG_SENTINEL)
$(PUSH_RELEASE_TAG_SENTINEL): | check-environment
	@echo \# Creating release tag
	git tag "$$DELTA_NEW_VERSION"
	git push
	git push --tags
	@echo \# See https://github.com/dandavison/delta/releases
	touch $(PUSH_RELEASE_TAG_SENTINEL)


BUMP_VERSION_IN_DOCUMENTATION_LINKS_SENTINEL=.make-sentinels/bump-version-in-documentation-links
bump-version-in-documentation-links: $(BUMP_VERSION_IN_DOCUMENTATION_LINKS_SENTINEL)
$(BUMP_VERSION_IN_DOCUMENTATION_LINKS_SENTINEL): | check-environment
	perl -pi -e "s,$$DELTA_OLD_VERSION,$$DELTA_NEW_VERSION,g" manual/src/full---help-output.md manual/src/installation.md
	rg -qF "$$DELTA_NEW_VERSION" manual/src/installation.md
	git add manual/src/full---help-output.md manual/src/installation.md
	git commit -m "Link to new binaries"
	touch $(BUMP_VERSION_IN_DOCUMENTATION_LINKS_SENTINEL)


.PHONY: \
	clean \
	release	\
	check-environment \
	bump-version \
	create-draft-release \
	push-release-tag \
	bump-version-in-documentation-links
