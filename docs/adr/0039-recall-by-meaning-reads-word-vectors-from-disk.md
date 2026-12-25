# Recall by meaning reads word vectors from disk

An Assistant can match memories by meaning with a pinned Model2Vec model, whose vector for each piece of a word Stampede averages itself. It is off until the user downloads it.

- Averaging vectors needs no inference runtime, native library or resident process, so it works the same on every Host and holds no memory between messages.
- The index holds one vector for each revision of a memory, in a folder named for the exact model. Another model never reads it, and turning the option off deletes the folder.
- Memories stay authoritative: a vector only counts for a memory that is still usable at the revision it was made from.
- An Assistant's earlier Threads are still searched by words alone.
- Rejected: transformer models through ONNX Runtime or Candle, which find more but add a native runtime or a much larger build to every Host.
- Rejected: a vector database or extension, as comparing a few thousand vectors takes milliseconds.
- Rejected: embedding services, which would send private memories off the Host.
