FROM public.ecr.aws/docker/library/alpine:3.22
COPY payload /payload
RUN grep -Fx 'COPY passed' /payload
CMD ["cat","/payload"]
