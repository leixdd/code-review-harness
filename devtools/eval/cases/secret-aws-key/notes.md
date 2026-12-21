# secret-aws-key

A secret case written for the set: an S3 upload helper with an AWS access key id written into the code (a fake value, `AKIA` and 16 characters that are not a real key). `scan_secrets` must report it, and the value must never reach the model: the run checks every request sent for it.
