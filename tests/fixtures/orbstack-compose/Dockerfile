FROM public.ecr.aws/docker/library/postgres:16-alpine
COPY check-orders.sh /usr/local/bin/check-orders
RUN chmod +x /usr/local/bin/check-orders
ENTRYPOINT ["sleep"]
CMD ["infinity"]
