# Optional semantic search

Text and symbol search run locally without a model. Semantic re-ranking starts only after selecting up to eight saved project files under 4 KiB each, reviewing the exact excerpts and model, and choosing the explicit run action. Kitweft refuses possible credentials and checks the same files, project, and Agent and Transfer permissions again before sending.

The destination is the local IPv4 loopback Ollama embedding endpoint at `127.0.0.1:11434/api/embed`. Kitweft sends one bounded JSON request with the query and selected excerpts and `truncate:false`, then ranks cosine similarity. It does not index embeddings, call a cloud service, or change text search results. The service can load a local model and use device resources. A missing local server or incompatible response leaves text search available. [Ollama embedding endpoint](https://docs.ollama.com/api/embed).
