PY ?= python3.12
IMAGE ?= localhost/grouse-tools:latest

.PHONY: test build image publish deeplink deeplink-stdio deeplink-uvx run run-stdio

test:
	PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=src:vendor $(PY) -m unittest discover -s tests -t . -v

build:
	uv build

# Needs UV_PUBLISH_TOKEN (or a ~/.pypirc) and the name `grouse-tools` free on PyPI.
publish: build
	uv publish

image:
	podman build -t $(IMAGE) -f Containerfile .

run:
	PYTHONPATH=src:vendor GROUSE_TOOLS_HTTP_PORT=8770 $(PY) run_http.py

run-stdio:
	$(PY) run_stdio.py

deeplink:
	@$(PY) scripts/deeplink.py $${URL:-http://grouse-tools:8770/mcp}

deeplink-stdio:
	@$(PY) scripts/deeplink.py --stdio $${PATH:-/opt/grouse-tools-mcp/run_stdio.py}

deeplink-uvx:
	@if [ -n "$${SPEC:-}" ]; then $(PY) scripts/deeplink.py --uvx "$$SPEC"; else $(PY) scripts/deeplink.py --uvx; fi
